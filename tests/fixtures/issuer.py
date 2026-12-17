"""Isolated OIDC discovery endpoint and Ed25519 issuer for HTTP MCP tests."""

import base64
import http.server
import json
from pathlib import Path
import ssl
import subprocess
import threading
import time


def encoded(value):
    return base64.urlsafe_b64encode(value).rstrip(b"=").decode()


class Issuer:
    def __init__(self, root):
        self.ca = Path(root) / "issuer-ca.pem"
        ca_key = Path(root) / "issuer-ca.key"
        tls_key = Path(root) / "issuer-server.key"
        csr = Path(root) / "issuer-server.csr"
        cert = Path(root) / "issuer-server.pem"
        config = Path(__file__).resolve().with_name("openssl.cnf")

        def openssl(*args):
            subprocess.run(
                ["openssl", *map(str, args)], check=True, capture_output=True
            )

        openssl(
            "req",
            "-config",
            config,
            "-x509",
            "-newkey",
            "rsa:2048",
            "-nodes",
            "-days",
            "1",
            "-subj",
            "/CN=Fixture CA",
            "-extensions",
            "fixture_ca",
            "-keyout",
            ca_key,
            "-out",
            self.ca,
        )
        openssl(
            "req",
            "-config",
            config,
            "-new",
            "-newkey",
            "rsa:2048",
            "-nodes",
            "-subj",
            "/CN=localhost",
            "-keyout",
            tls_key,
            "-out",
            csr,
        )
        openssl(
            "x509",
            "-req",
            "-days",
            "1",
            "-in",
            csr,
            "-CA",
            self.ca,
            "-CAkey",
            ca_key,
            "-CAcreateserial",
            "-extfile",
            config,
            "-extensions",
            "localhost_server",
            "-out",
            cert,
        )
        self.key = Path(root) / "access-signing.pem"
        subprocess.run(
            ["openssl", "genpkey", "-algorithm", "ed25519", "-out", str(self.key)],
            check=True,
        )
        der = subprocess.check_output(
            ["openssl", "pkey", "-in", str(self.key), "-pubout", "-outform", "DER"]
        )
        jwk = {
            "kty": "OKP",
            "crv": "Ed25519",
            "kid": "local",
            "alg": "EdDSA",
            "use": "sig",
            "x": encoded(der[-32:]),
        }
        issuer = self

        class Handler(http.server.BaseHTTPRequestHandler):
            def do_GET(self):
                if self.path == "/.well-known/openid-configuration":
                    body = {"issuer": issuer.url, "jwks_uri": issuer.url + "/keys"}
                elif self.path == "/keys":
                    body = {"keys": [jwk]}
                else:
                    self.send_error(404)
                    return
                payload = json.dumps(body).encode()
                self.send_response(200)
                self.send_header("Content-Length", str(len(payload)))
                self.send_header("Content-Type", "application/json")
                self.end_headers()
                self.wfile.write(payload)

            def log_message(self, *args):
                pass

        self.server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Handler)
        tls = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
        tls.load_cert_chain(str(cert), str(tls_key))
        self.server.socket = tls.wrap_socket(self.server.socket, server_side=True)
        self.url = f"https://127.0.0.1:{self.server.server_port}"
        self.thread = threading.Thread(target=self.server.serve_forever, daemon=True)
        self.thread.start()

    def token(self, audience, **overrides):
        claims = {
            "iss": self.url,
            "sub": "owner",
            "aud": audience,
            "exp": int(time.time()) + 300,
        }
        claims.update(overrides)
        parts = [
            encoded(json.dumps(obj).encode())
            for obj in ({"alg": "EdDSA", "kid": "local", "typ": "at+jwt"}, claims)
        ]
        # OpenSSL requires a seekable input to sign Ed25519 with pkeyutl.
        message = self.key.with_suffix(".input")
        message.write_bytes(".".join(parts).encode())
        sig = subprocess.check_output(
            [
                "openssl",
                "pkeyutl",
                "-sign",
                "-rawin",
                "-inkey",
                str(self.key),
                "-in",
                str(message),
            ]
        )
        return ".".join([*parts, encoded(sig)])

    def close(self):
        self.server.shutdown()
        self.server.server_close()
        self.thread.join()
