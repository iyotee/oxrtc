# Security

This page is for whoever runs oxrtc: what is reachable by default, what to set
before exposing it, and what oxrtc does about the threats a camera gateway
faces. The full model - assets, adversaries, every threat with its control
and the test that proves it - is [THREAT_MODEL.md](THREAT_MODEL.md).

A camera gateway holds the cameras' passwords and sits on the network where
the cameras live: a gateway that can be made to run a command is a way into
that network. oxrtc's rule is that **no request, from any address, can run a
program or read a file**, and that nothing that changes the server is open
until the configuration file says so.

## What is open by default

| Listener | Default | Who reaches it | What protects it |
|---|---|---|---|
| HTTP API and web interface (`api.listen`) | `127.0.0.1:1984`: this machine only | local programs | a credential on **every** request, loopback included; oxrtc refuses to start without one unless `api.allow_unauthenticated: true` says otherwise |
| RTSP server (`rtsp.listen`) | `127.0.0.1:8554`: this machine only | local programs (a recorder, FFmpeg) | **nothing by default**: set `rtsp.username` and `rtsp.password` to ask every reader, loopback included |
| HTTPS (`api.tls_listen`), RTSPS (`rtsp.tls_listen`), a Unix socket (`api.unix_listen`) | **off** until the file names them | as the plain listeners | the same credentials, bounds and deadlines as the plain ones; a TLS handshake is cut after 10 s; the Unix socket is the file system's (its directory's permissions), and its connections are bounded in all |
| WebRTC media (`webrtc.listen`) | `:8555` UDP and TCP, every interface | anyone on the network | only sessions made through the authenticated API use it; media is encrypted (DTLS-SRTP); a TCP connection no session claims within 10 s is closed |
| HLS and DASH session routes (`/api/hls/...`) | on the API's address | whoever holds a session's id | the id: 128 random bits handed out only by an authenticated request, gone with the session (5 s without a request), never logged |
| Prometheus page (`metrics.enabled`, `GET /metrics`, or `metrics.listen`) | **off** until the file turns it on | whoever the listener reaches | a scrape credential of its own (`metrics.token`, or `metrics.username` and `metrics.password`) that reads this page and nothing else, or an explicit `metrics.allow_unauthenticated: true` (logged at every start); MediaMTX's default lets loopback read its page with no credential, oxrtc's does not (D166) |

go2rtc 1.9.15, by comparison, listens on `:1984` and `:8554` on every
interface, asks no credential of a caller on loopback (measured: a wrong
password from `127.0.0.1` is let in on RTSP), and has `exec:`, `echo:` and
`expr:` sources that run commands through its API.

## Before exposing it

1. **Set a long random `api.password`** (and `api.token` for programs), or
   `api.token` alone. The web interface's login page takes either, typed
   once: the browser then holds an `HttpOnly`, `SameSite=Strict` session
   cookie (`Secure` behind a TLS proxy that says `X-Forwarded-Proto: https`),
   ended by *Log out*, by 8 hours unused or 24 hours after the login; 5
   wrong logins from one address in a minute, or 30 from all, and every
   login waits for the minute's end (D58).
2. **Serve over TLS.** On a network you do not trust, give oxrtc a
   certificate (`api.tls_listen`, `api.tls_cert`, `api.tls_key`: PEM text or
   the path of a file, as go2rtc's; `rtsp.tls_listen` and its two keys for
   RTSPS, as MediaMTX's `rtspsAddress`) and keep `api.listen` on loopback or
   empty, or terminate TLS in a reverse proxy (below): the choice is yours,
   the proxy is no longer needed for it (D62). Basic authentication over plain
   HTTP gives the password to anyone on the path. A certificate that cannot be
   read, a key that is not its own, or a listener without both stops the start
   with a message naming the key; neither is ever logged.
3. **Protect RTSP before it leaves loopback**: `rtsp.username` and
   `rtsp.password` (Digest or Basic; Digest never sends the password).
   Leave `rtsp.local_auth` at `true`, so that a local process - or a web
   backend tricked into a request (SSRF) - needs it too.
4. **Leave the `api.allow_*` switches off** unless you need them:
   `allow_config_read` hands out the file with every credential in it,
   `allow_config_write` lets the API rewrite it (never `api.allow_*`, the
   authentication switches nor `ffmpeg:`), `allow_restart` and `allow_exit`
   let the API stop the server, `allow_reload` lets it read the file again
   (it applies only what the operator's own file says; a file that does not
   load changes nothing). `allow_stream_changes` (on, because openIVR
   and Home Assistant add their cameras through it) can be turned off when the
   file is the only source of streams.
5. **Leave `api.origin` empty.** It refuses a page of another site that would
   use the credential the browser holds for oxrtc (a WebSocket, a form posted
   to `/api/restart`). `"*"` removes that guard; behind a reverse proxy, pass
   the browser's `Host` on instead. A dashboard of another origin is named in
   a list (`origin: [http://ha.lan:8123]`, D59) rather than `"*"`: every other
   site stays refused. Likewise `api.frame_ancestors` names the sites allowed
   to frame the pages; leave it empty unless a dashboard frames them.
6. **Open the WebRTC port, and only it,** to viewers outside the LAN (UDP and
   TCP 8555), or give them a TURN server (`webrtc.ice_servers`). The API need
   not be reachable by them directly. A TURN server that runs with a shared
   secret (coturn's `use-auth-secret`) is used without a long-lived password:
   `username: AUTH_SECRET` and the secret as `credential` make oxrtc generate
   a pair that dies in 24 hours (renewed after 12), so a log or a leaked file
   shows a credential that has expired by the time anyone uses it; the secret
   itself is as sensitive as any password of the file (point 7).
7. **Keep the file private** (`chmod 600`, the service's own user): it holds
   the cameras' and the API's passwords. oxrtc never writes it unless
   `api.allow_config_write` says so, and then with the file's own permissions.
8. **On Linux keep `oxrtc-exec` beside `oxrtc`**: FFmpeg then runs confined
   (below). Without it oxrtc says so at start and runs FFmpeg unconfined.
9. **Run as an unprivileged user.** oxrtc needs no privilege; bind ports
   above 1024 or let the proxy hold 443.
10. **Check certificates where the network is not yours**: an `rtsps` camera
    with `#verify`; an `https` webcam is verified unless its source says
    `#insecure`.

A configuration for a server reached from the LAN, the API behind a proxy:

```yaml
api:
  listen: "127.0.0.1:1984"
  username: "admin"
  password: "a long random password"
  allow_stream_changes: false
rtsp:
  listen: ":8554"
  username: "recorder"
  password: "another long random password"
webrtc:
  listen: ":8555"
  candidates: ["192.168.1.20"]
```

## Behind a reverse proxy

The proxy terminates TLS, passes the browser's `Host` on (so that the
cross-site rule recognises the server's own pages), carries the WebSocket
upgrade, and, when it serves oxrtc under a path, names that path in
`X-Forwarded-Prefix`: the `Location` of a WebRTC answer then names the
session under it (`/oxrtc/api/webrtc/<id>`), where the web player and any
WHEP client end it with a `DELETE`. Without it that `DELETE` goes to
`/api/webrtc/<id>` outside the path and is lost (the session still ends
when the browser closes the connection). oxrtc pings every WebSocket every
20 s.

    # nginx
    location /oxrtc/ {
        proxy_pass http://127.0.0.1:1984/;
        proxy_http_version 1.1;
        proxy_set_header Host $http_host;
        proxy_set_header Upgrade $http_upgrade;
        proxy_set_header Connection "upgrade";
        proxy_set_header X-Forwarded-Prefix /oxrtc;
        proxy_read_timeout 120s;
    }

    # Caddy 2 (passes Host and the upgrade on by default)
    nvr.example.net {
        handle_path /oxrtc/* {
            reverse_proxy 127.0.0.1:1984 {
                header_up X-Forwarded-Prefix /oxrtc
            }
        }
    }

A proxy that cannot pass `Host` on sets `api.origin: "*"`, the credential
then being the only guard.

**The client behind the proxy.** Every request reaches oxrtc from the proxy's
address, so the per-address bounds (D9) count all the viewers as one. List the
proxy in `api.trusted_proxies` (an address or a network, MediaMTX's
`apiTrustedProxies`): from a listed peer, and from it alone, the client is the
right-most hop of `X-Forwarded-For` (then `Forwarded`, then `X-Real-IP`) that
is not itself listed, and the WebRTC, HLS, MP4 and WebSocket limits, the failed
logins, the consumer listing and the log count it, not the proxy. A header
from a peer that is not listed is never read: a viewer cannot pose as another
or dodge its own bound by writing one, and the entries to the left of the
last untrusted hop are never read either. A proxy in front of RTSP writes the
PROXY protocol (HAProxy, version 1 or 2: nginx `proxy_protocol on`, HAProxy
`send-proxy-v2`) and is listed in `rtsp.trusted_proxies`
(MediaMTX's `rtspTrustedProxies`): a listed peer that sends no header is
served as itself (a program on the proxy's own host), one that sends a bad
header, or nothing within 5 s, is closed.

Under a path, `api.base_path: /oxrtc` serves every route and page under it
(go2rtc's `base_path`), so the proxy need not strip it: pass the request
through unchanged and name no `X-Forwarded-Prefix` for it (a prefix the proxy
strips and names is still honoured, before `base_path`).

    # nginx, TLS to oxrtc as well, the client's address passed on
    location /oxrtc/ {
        proxy_pass https://127.0.0.1:8443;   # api.tls_listen, api.base_path: /oxrtc
        proxy_set_header X-Forwarded-For $proxy_add_x_forwarded_for;
        proxy_set_header Host $http_host;
        proxy_set_header Upgrade $http_upgrade;
        proxy_set_header Connection "upgrade";
    }

## What oxrtc does about it

| Threat | oxrtc | go2rtc 1.9.15 |
|---|---|---|
| A local process or an SSRF reaching the API | a credential on every request, loopback included | loopback trusted unless `api.local_auth: true` |
| A source that runs a command | none exists: `exec:`, `echo:`, `expr:` refused; `ffmpeg:` names templates of the file, never arguments; FFmpeg runs from an argument vector, never a shell | `exec:`, `echo:`, `expr:` through the API (its `allow_paths` and `modules` restrict them) |
| The API changing the server | every route that does is off until the file allows it (`api.allow_*`), except stream changes | every route open to a caller it lets in, unless `api.allow_paths` narrows them |
| A page of another site using the browser's credential | refused (`403`) for the WebSocket and every change; a `GET` of another site never sets a stream | checked on the WebSocket alone; its `POST` routes take another site's form (measured) |
| The web interface framed or scripted by another page | Content-Security-Policy with this server's scripts only and frames by the sites `api.frame_ancestors` lists only (none by default), `X-Frame-Options: SAMEORIGIN`, `nosniff`; every text shown as text | none of the three headers, so any site frames its pages (measured) |
| Credentials in logs and answers | every source shown as `rtsp://***@host/...`: in the log, `/api/streams`, errors, the web interface; TURN credentials and the API's never logged | sources masked in `/api/streams` |
| A password kept in the file, or put into it by a value that is not what it seems | `${NAME}` takes it from the environment, `env:` or `$CREDENTIALS_DIRECTORY` (systemd `LoadCredential=`), so the file holds none; the value is the scalar's text and nothing else (a ` #`, a `: ` or a line break in it cannot end the line, add a key or add a stream), a name is 1 to 128 of `A-Za-z0-9_.-` (never a path) and a credential a regular file of 64 KiB; every substituted value is hidden wherever it appears, as a URL's password is | pasted into the text, so a value can add a stream or end the line; `${../../x}` reads a file out of the credentials directory; a value is masked only when found |
| A compromised FFmpeg (a hostile camera's stream exploiting a decoder) | on Linux, through `oxrtc-exec`: killed with oxrtc even on `SIGKILL`, no new privileges, 4 GiB of address space, no file written, Landlock read-only to the system's libraries (not the configuration, not oxrtc's environment); on Windows a job object that dies with oxrtc | an ordinary child process, which outlives a killed go2rtc |
| A camera or a viewer exhausting memory | every queue, buffer, map and connection count bounded, each with a test: a frame 8 MiB, a viewer's queue 2 s or 8 MiB, a recorder's 10 s or 32 MiB, one budget for every HTTP and WebSocket reader (`api.output_memory`) | no budget for its RTSP readers (measured) |
| A viewer posing as another through a forwarding header, or all viewers counted as the proxy | `X-Forwarded-For` is read from the peers of `api.trusted_proxies` only, right to left to the first hop that is not listed; PROXY protocol headers from `rtsp.trusted_proxies` only | go2rtc only writes the header's text beside the peer's address in a consumer's listing, believed from any caller (`pkg/core/connection.go`), and counts no address; MediaMTX has both lists |
| A TLS handshake held open, or a certificate leaked | 5 s from the first byte, the slots freed with the connection (2 s at most after); neither the certificate nor the key is logged or answered | `ReadHeaderTimeout` 5 s on the server; a bad certificate is logged and the server runs on without TLS (read from its source; the handshake's time is measured in D62) |
| A flood of connections | 256 API connections (128 per address), 256 RTSP (128 per address), 64 WebRTC sessions (32 per address), 128 WebSockets (64 per address), 64 HLS sessions (16 per address); request heads within 10 s; FFmpeg processes 64 | no head deadline on RTSP, no ping on a WebSocket (a silent one stays open: measured), no cap on FFmpeg processes |
| Malformed input from a camera or a client | no panic on input (the workspace denies `unwrap`, `expect`, indexing); every parser of network input fuzzed, with a property test over the same harness | - |

Not covered (THREAT_MODEL.md says why): FFmpeg's network access (it can reach
what oxrtc reaches), system-call filtering, Windows confinement beyond the job
object, an `rtsps` camera without `#verify` against someone who can answer in
its place. Release archives carry a SHA-256 sum and an SBOM, and are not
signed.

## What to send with a bug report

`GET /api/v1/diagnostics` (needs `api.allow_config_read: true`) answers a zip of 8 MiB at most. It holds the effective
configuration, the versions of oxrtc, the compiler and FFmpeg, the listeners and limits, the readers by kind, what
`GET /api/stack` says, the metrics page and the last 2,000 log lines. Every credential, every secret query value,
every value the server was told is a secret and every user name of the configuration is `***` in every file, and
client addresses are left out unless you add `?addresses=1`. Read it before you send it: stream names, host names of
your cameras and the log's wording are in it. A non-zero `oxrtc_panics_total` (or `panics:` in `GET /api/stack`) is a
bug in oxrtc: say so in the report.

## Verifying a release

Every archive and `SHA256SUMS` of a release has a Sigstore bundle beside it
(`<asset>.sigstore.json`), made by the release workflow with GitHub's OIDC
identity - **no signing key exists** to leak, rotate or lose - and recorded in
Sigstore's public transparency log. The images are signed the same way, by
digest. With [cosign](https://docs.sigstore.dev/cosign/installation/) 2 or later:

```sh
v=v0.3.1; asset=oxrtc-$v-linux-arm64.tar.gz
curl -LO https://github.com/iyotee/oxrtc/releases/download/$v/$asset
curl -LO https://github.com/iyotee/oxrtc/releases/download/$v/$asset.sigstore.json
cosign verify-blob \
  --bundle $asset.sigstore.json \
  --certificate-identity "https://github.com/iyotee/oxrtc/.github/workflows/release.yml@refs/tags/$v" \
  --certificate-oidc-issuer https://token.actions.githubusercontent.com \
  $asset

cosign verify \
  --certificate-identity-regexp '^https://github.com/iyotee/oxrtc/\.github/workflows/release\.yml@refs/tags/v' \
  --certificate-oidc-issuer https://token.actions.githubusercontent.com \
  ghcr.io/iyotee/oxrtc:0.3.1
```

The Home Assistant app image, `ghcr.io/iyotee/oxrtc-app:<version>`, is signed by
the same workflow and checked with the same `cosign verify` (D254).

The first command says the asset was made by that workflow, from that tag, in
that repository. Every asset and image also has GitHub's own attestation, which
the GitHub command line checks with no other tool (as MediaMTX's archives can
be): `gh attestation verify $asset --repo iyotee/oxrtc`, and `gh attestation
verify oci://ghcr.io/iyotee/oxrtc:0.3.1 --repo iyotee/oxrtc` for an image. `SHA256SUMS` is signed too, and covers every other asset (the
SBOMs among them): `sha256sum -c --ignore-missing SHA256SUMS` after verifying
its bundle checks them all. `scripts/release_local.py` makes the same archives on
a developer's machine (fixed file order and timestamps, so the same binaries
make the same archive), and none names a path of the machine that built it
(D64, [PACKAGING.md](PACKAGING.md)). The compiled binaries themselves are not
claimed to be bit-for-bit reproducible across machines (D33): what ties an
asset to its source is the signature, not a rebuild.

Releases up to 0.3.0 are not signed (the version in the commands above is an example: use a release's own). A release made on a developer's
machine because Actions could not run (D33) is not signed either, and says so.

## Reporting a vulnerability

Please report it privately through the repository's GitHub security advisories
("Report a vulnerability" on the Security tab), not in a public issue.

**Supported versions**: the latest release, and no other. A fix is made on
`main` and published in the next release; it is not carried back to an older
one. oxrtc is maintained by one person, who aims to answer a report within 7
days and to say within 14 whether it is confirmed and what happens next.
