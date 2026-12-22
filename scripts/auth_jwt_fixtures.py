"""Mints the JWT test fixtures of F20X2 with PyJWT and cryptography.

Run by hand, with the openIVR venv (never a build step):

    K:/LABS/CascadeProjects/openIVR/venv/Scripts/python.exe -I scripts/auth_jwt_fixtures.py

It writes under crates/auth/tests/fixtures/jwt/: public keys (PEM), a JWKS
holding the same keys, and tokens.json with every token and what a verifier
must do with it. The private keys are made in memory and thrown away: these
fixtures are test material, regenerating them regenerates the golden file of
scripts/auth_jwt_golden_mtx.py as well.
"""

import base64
import datetime
import hashlib
import hmac
import json
import pathlib
import sys

import jwt
from cryptography import x509
from cryptography.hazmat.primitives import hashes, serialization
from cryptography.hazmat.primitives.asymmetric import ec, ed25519, rsa
from cryptography.hazmat.primitives.asymmetric.utils import decode_dss_signature
from cryptography.x509.oid import NameOID
from jwt.algorithms import get_default_algorithms

OUT = pathlib.Path(__file__).resolve().parent.parent / "crates/auth/tests/fixtures/jwt"
FAR = 4102444800  # 2100-01-01
PAST = 1577836800  # 2020-01-01
ISSUER = "https://idp.example"
AUDIENCE = "oxrtc"
CLAIM = "oxrtc_permissions"
READ_ALL = [{"action": "read", "path": ""}]
SECRET = b"a shared secret of at least 32 bytes, for tests only"


def b64(data: bytes) -> str:
    return base64.urlsafe_b64encode(data).rstrip(b"=").decode()


def raw(header: str, payload: str, signature: bytes = b"") -> str:
    """A token from text, for the cases PyJWT refuses to write."""
    return f"{b64(header.encode())}.{b64(payload.encode())}.{b64(signature)}"


def claims(**more):
    base = {"iss": ISSUER, "aud": AUDIENCE, "sub": "alice", "exp": FAR, CLAIM: READ_ALL}
    base.update(more)
    return {k: v for k, v in base.items() if v is not None}


def pem_public(key) -> str:
    return key.public_bytes(serialization.Encoding.PEM, serialization.PublicFormat.SubjectPublicKeyInfo).decode()


def certificate(private, public_algorithm) -> str:
    name = x509.Name([x509.NameAttribute(NameOID.COMMON_NAME, "oxrtc test key")])
    now = datetime.datetime(2020, 1, 1, tzinfo=datetime.timezone.utc)
    built = (
        x509.CertificateBuilder()
        .subject_name(name)
        .issuer_name(name)
        .public_key(private.public_key())
        .serial_number(x509.random_serial_number())
        .not_valid_before(now)
        .not_valid_after(now + datetime.timedelta(days=3650))  # long expired: dates are not checked
        .sign(private, public_algorithm)
    )
    return built.public_bytes(serialization.Encoding.PEM).decode()


def main() -> None:
    OUT.mkdir(parents=True, exist_ok=True)
    rsa_key = rsa.generate_private_key(65537, 2048)
    rsa_other = rsa.generate_private_key(65537, 2048)
    rsa_small = rsa.generate_private_key(65537, 1024)
    p256 = ec.generate_private_key(ec.SECP256R1())
    p384 = ec.generate_private_key(ec.SECP384R1())
    p521 = ec.generate_private_key(ec.SECP521R1())
    ed = ed25519.Ed25519PrivateKey.generate()
    ed_other = ed25519.Ed25519PrivateKey.generate()

    keys = {  # name -> (private, algorithms, kid)
        "rsa": (rsa_key, ["RS256", "RS384", "RS512", "PS256", "PS384", "PS512"], "rsa-1"),
        "p256": (p256, ["ES256"], "p256-1"),
        "p384": (p384, ["ES384"], "p384-1"),
        "p521": (p521, ["ES512"], "p521-1"),
        "ed": (ed, ["EdDSA"], "ed-1"),
    }
    files = {
        "rsa2048.pem": pem_public(rsa_key.public_key()),
        "rsa1024.pem": pem_public(rsa_small.public_key()),
        "rsa2048_pkcs1.pem": rsa_key.public_key()
        .public_bytes(serialization.Encoding.PEM, serialization.PublicFormat.PKCS1)
        .decode(),
        "p256.pem": pem_public(p256.public_key()),
        "p384.pem": pem_public(p384.public_key()),
        "p521.pem": pem_public(p521.public_key()),
        "ed25519.pem": pem_public(ed.public_key()),
        "rsa2048_cert.pem": certificate(rsa_key, hashes.SHA256()),
        "p256_cert.pem": certificate(p256, hashes.SHA256()),
    }
    # keys of the fuzz harness: nobody holds their private halves, so no token can verify under them
    files["fuzz_rsa2048.pem"] = pem_public(rsa.generate_private_key(65537, 2048).public_key())
    files["fuzz_p256.pem"] = pem_public(ec.generate_private_key(ec.SECP256R1()).public_key())
    files["two_keys.pem"] = files["rsa2048.pem"] + files["p256.pem"]
    for name, text in files.items():
        (OUT / name).write_text(text, newline="\n")

    algs = get_default_algorithms()
    jwks = {"keys": []}
    for name, (private, supported, kid) in keys.items():
        jwk = json.loads(algs[supported[0]].to_jwk(private.public_key()))
        jwk.update({"kid": kid, "use": "sig"})
        jwks["keys"].append(jwk)
    small = json.loads(algs["RS256"].to_jwk(rsa_small.public_key()))
    small.update({"kid": "small-1", "use": "sig"})
    jwks["keys"].append(small)  # the 1024-bit key is in the JWKS MediaMTX reads, never in oxrtc's key set
    (OUT / "jwks.json").write_text(json.dumps(jwks, indent=1) + "\n", newline="\n")
    (OUT / "hs_secret.txt").write_text(SECRET.decode() + "\n", newline="\n")

    cases = []

    def add(name, token, expect, why, **extra):
        cases.append({"name": name, "token": token, "expect": expect, "why": why, **extra})

    def signed(alg, key, kid, payload=None, headers=None):
        head = {"kid": kid, **(headers or {})}
        return jwt.encode(payload if payload is not None else claims(), key, algorithm=alg, headers=head)

    # one good token per algorithm, from PyJWT
    for name, (private, supported, kid) in keys.items():
        for alg in supported:
            add(f"good_{alg}", signed(alg, private, kid), "ok", f"a {alg} token from PyJWT", alg=alg, key=name)
    for alg in ("HS256", "HS384", "HS512"):
        add(f"good_{alg}", jwt.encode(claims(), SECRET, algorithm=alg), "ok", f"a {alg} token from PyJWT", alg=alg, key="secret", mtx_na=True)

    rs = signed("RS256", rsa_key, "rsa-1")
    # claims
    add("aud_array", signed("RS256", rsa_key, "rsa-1", claims(aud=["other", AUDIENCE])), "ok", "aud as an array that holds the audience")
    add("perms_as_string", signed("RS256", rsa_key, "rsa-1", claims(**{CLAIM: json.dumps(READ_ALL)})), "ok", "the permissions claim as a JSON string (a Keycloak mapper's shape)")
    add("no_sub", signed("RS256", rsa_key, "rsa-1", claims(sub=None)), "ok", "no sub")
    add("no_exp", signed("RS256", rsa_key, "rsa-1", claims(exp=None)), "ok", "no exp (MediaMTX takes it; require_exp refuses it)", variant="require_exp")
    add("typ_at_jwt", signed("RS256", rsa_key, "rsa-1", headers={"typ": "at+jwt"}), "ok", "typ at+jwt")
    add("path_other", signed("RS256", rsa_key, "rsa-1", claims(**{CLAIM: [{"action": "read", "path": "cam2"}]})), "ok", "valid token whose permission names another path: verifies, the permission does not cover cam1", by_permission=True)
    add("expired", signed("RS256", rsa_key, "rsa-1", claims(exp=PAST)), "refuse", "exp in 2020")
    add("not_yet", signed("RS256", rsa_key, "rsa-1", claims(nbf=FAR)), "refuse", "nbf in 2100")
    add("wrong_iss", signed("RS256", rsa_key, "rsa-1", claims(iss="https://evil.example")), "refuse", "another issuer")
    add("wrong_aud", signed("RS256", rsa_key, "rsa-1", claims(aud="someone-else")), "refuse", "another audience")
    add("exp_string", signed("RS256", rsa_key, "rsa-1", claims(exp=str(FAR))), "refuse", "exp as a string (MediaMTX lets it through)", better=True)
    add("no_permissions", signed("RS256", rsa_key, "rsa-1", claims(**{CLAIM: None})), "refuse", "no permissions claim")
    add("unknown_action", signed("RS256", rsa_key, "rsa-1", claims(**{CLAIM: [{"action": "explode", "path": ""}]})), "refuse", "an action that does not exist")
    add("unknown_field", signed("RS256", rsa_key, "rsa-1", claims(**{CLAIM: [{"action": "read", "path": "", "paht": "x"}]})), "refuse", "a rule with a field nobody knows")

    # signatures and keys
    body = json.dumps(claims(), separators=(",", ":"))
    add("alg_none", raw(json.dumps({"alg": "none", "typ": "JWT"}), body), "refuse", "alg none, empty signature")
    add("alg_none_upper", raw(json.dumps({"alg": "NONE", "typ": "JWT"}), body), "refuse", "alg NONE")
    pub_pem = files["rsa2048.pem"].encode()
    confusion_head = json.dumps({"alg": "HS256", "typ": "JWT", "kid": "rsa-1"}, separators=(",", ":"))
    signing = f"{b64(confusion_head.encode())}.{b64(body.encode())}"
    mac = hmac.new(pub_pem, signing.encode(), hashlib.sha256).digest()
    add("hs256_with_rsa_public_key", f"{signing}.{b64(mac)}", "refuse", "HS256 signed with the RSA public key's PEM as the secret (algorithm confusion)", confusion=True)
    es_head = json.dumps({"alg": "ES256", "typ": "JWT", "kid": "p256-1"}, separators=(",", ":"))
    es_input = f"{b64(es_head.encode())}.{b64(body.encode())}"
    der = p256.sign(es_input.encode(), ec.ECDSA(hashes.SHA256()))
    add("es256_der_signature", f"{es_input}.{b64(der)}", "refuse", "an ES256 signature in DER, not raw r||s")
    r, s = decode_dss_signature(der)
    add("es256_raw_signature", f"{es_input}.{b64(r.to_bytes(32, 'big') + s.to_bytes(32, 'big'))}", "ok", "the same signature as raw r||s")
    head_part, body_part, sig_part = rs.split(".")
    add("truncated_signature", f"{head_part}.{body_part}.{sig_part[:-12]}", "refuse", "the signature cut short")
    add("flipped_signature", f"{head_part}.{body_part}.{('A' if sig_part[0] != 'A' else 'B') + sig_part[1:]}", "refuse", "one signature character changed")
    add("kid_mismatch", signed("RS256", rsa_key, "no-such-kid"), "refuse", "a kid no key has")
    add("other_key_same_kid", signed("RS256", rsa_other, "rsa-1"), "refuse", "signed by another RSA key under the right kid")
    add("other_ed_key", signed("EdDSA", ed_other, "ed-1"), "refuse", "signed by another Ed25519 key")
    add("huge_kid", signed("RS256", rsa_key, "k" * 3000), "refuse", "a 3 KiB kid (header over 1 KiB)")
    add("crit_header", signed("RS256", rsa_key, "rsa-1", headers={"crit": ["exp"]}), "refuse", "a crit header", better=True)
    add("rs256_with_ed_kid", signed("RS256", rsa_key, "ed-1"), "refuse", "kid of an Ed25519 key on an RS256 token")
    # claim smuggling: the same key twice
    dup_last_ok = '{"iss":"%s","aud":"%s","sub":"alice","exp":1,"exp":%d,"%s":%s}' % (ISSUER, AUDIENCE, FAR, CLAIM, json.dumps(READ_ALL))
    dup_first_ok = '{"iss":"%s","aud":"%s","sub":"alice","exp":%d,"exp":1,"%s":%s}' % (ISSUER, AUDIENCE, FAR, CLAIM, json.dumps(READ_ALL))
    for name, text, why in (("dup_exp_last_wins_valid", dup_last_ok, "exp twice, the last one is valid (golang keeps it)"), ("dup_exp_first_wins_valid", dup_first_ok, "exp twice, the last one is expired")):
        sig = jwt.api_jws.PyJWS().encode(text.encode(), rsa_key, algorithm="RS256", headers={"kid": "rsa-1"})
        add(name, sig, "refuse", why, better=(name == "dup_exp_last_wins_valid"))
    # an RSA key under 2048 bits is a key-loading matter: the token is good
    add("rsa1024_token", jwt.encode(claims(), rsa_small, algorithm="RS256", headers={"kid": "small-1"}), "refuse", "signed by a 1024-bit key: the key itself is refused", better=True, key_file="rsa1024.pem")

    (OUT / "tokens.json").write_text(json.dumps({"issuer": ISSUER, "audience": AUDIENCE, "claim": CLAIM, "cases": cases}, indent=1) + "\n", newline="\n")
    seeds = OUT.parent.parent.parent.parent.parent / "fuzz/seeds/jwt_token"
    seeds.mkdir(parents=True, exist_ok=True)
    for case in cases:
        (seeds / case["name"]).write_text(case["token"], newline="")
    print(f"{len(cases)} tokens, {len(files)} key files in {OUT}")


if __name__ == "__main__":
    sys.exit(main())
