# JWT test fixtures (F20X2)

Test material only: nothing here protects anything. Made by `scripts/auth_jwt_fixtures.py`
(PyJWT 2.14, cryptography 50, run with the openIVR venv): the keys are generated in memory,
their PUBLIC halves are written here (`*.pem`, `jwks.json`), and the private halves are thrown
away, so no token can be minted again and the files hold nothing secret. `hs_secret.txt` is the
shared secret of the `HS*` tokens, a sentence that says what it is.

- `tokens.json`: 43 tokens and what a verifier must do with each (`expect`, and the flags
  `better`: oxrtc is stricter than MediaMTX on purpose, `mtx_na`: MediaMTX cannot be asked,
  `by_permission`: the verdict is the permission's). `exp` is 2100-01-01 for the good ones and
  2020-01-01 for the expired one, so the tests do not age; the verifier takes `now` as a
  parameter.
- `jwks.json`: the keys as a JWKS (one 1024-bit key under the kid `small-1`, which oxrtc refuses
  to load and MediaMTX uses).
- `fuzz_*.pem`: keys of the fuzz harness, whose private halves nobody ever held.
- `../golden/mediamtx_jwt.json`: MediaMTX 1.21.3's verdict on each token
  (`scripts/auth_jwt_golden_mtx.py`).

Regenerating the fixtures changes every key and token: run both scripts, in that order, and the
`golden` test says whether the counts in D155 still hold.
