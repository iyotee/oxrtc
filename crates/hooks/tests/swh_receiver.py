"""An independent receiver of oxrtc's web hooks, for tests/standardwebhooks.rs.

Uses the `standardwebhooks` library (the reference verifier of the
specification), not oxrtc's own code: a signature is proven by a library that
oxrtc did not write. Prints the port it listens on, serves `argv[2]` requests,
answers 200 to a verified one and 400 to any other, then prints
`VERIFIED <n> REJECTED <m>` and exits.

    python swh_receiver.py <secret> <requests>
"""

import json
import sys
from http.server import BaseHTTPRequestHandler, HTTPServer

from standardwebhooks import Webhook

secret, wanted = sys.argv[1], int(sys.argv[2])
verifier = Webhook(secret)
verified, rejected, ids = 0, 0, []


class Handler(BaseHTTPRequestHandler):
    def do_POST(self):
        global verified, rejected
        body = self.rfile.read(int(self.headers.get("content-length", "0")))
        headers = {k.lower(): v for k, v in self.headers.items()}
        try:
            verifier.verify(body, headers)
            event = json.loads(body)
            assert event["id"] == headers["webhook-id"]
            ids.append(event["id"])
            verified += 1
            status = 200
        except Exception as error:  # a bad signature, a bad timestamp, a bad body
            sys.stderr.write("rejected: %r\n" % (error,))
            rejected += 1
            status = 400
        self.send_response(status)
        self.send_header("content-length", "0")
        self.end_headers()

    def log_message(self, *args):
        pass


server = HTTPServer(("127.0.0.1", 0), Handler)
print(server.server_address[1], flush=True)
while verified + rejected < wanted:
    server.handle_request()
print("VERIFIED %d REJECTED %d" % (verified, rejected), flush=True)
print("IDS " + " ".join(ids), flush=True)
