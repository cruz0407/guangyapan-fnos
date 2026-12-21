"""Loopback TLS negative test; trust the ephemeral cert only in the Python control."""
import http.server
import json
import ssl
import subprocess
import sys
import tempfile
import threading
import urllib.request
from pathlib import Path


class Handler(http.server.BaseHTTPRequestHandler):
    def do_GET(self):
        self.send_response(200)
        self.send_header('Content-Length', '4')
        self.end_headers()
        self.wfile.write(b'test')


with tempfile.TemporaryDirectory() as directory:
    root = Path(directory)
    cert, key = root / 'cert.pem', root / 'key.pem'
    subprocess.run(['openssl', 'req', '-x509', '-newkey', 'rsa:2048', '-nodes',
                    '-days', '1', '-subj', '/CN=localhost', '-addext',
                    'subjectAltName=IP:127.0.0.1', '-keyout', key, '-out', cert],
                   capture_output=True, check=True)
    ctx = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    ctx.load_cert_chain(cert, key)
    with http.server.HTTPServer(('127.0.0.1', 0), Handler) as server:
        server.socket = ctx.wrap_socket(server.socket, server_side=True)
        threading.Thread(target=server.serve_forever, daemon=True).start()
        url = f'https://127.0.0.1:{server.server_port}/file'
        with urllib.request.urlopen(url, context=ssl.create_default_context(cafile=str(cert)), timeout=5) as response:
            assert response.read() == b'test'
        out = root / 'out'
        out.write_bytes(b'GOOD')
        proc = subprocess.run([sys.argv[1]], input=json.dumps({'url': url, 'output_path': str(out)}),
                              text=True, capture_output=True, timeout=45, check=True)
        try:
            result = json.loads(proc.stdout.splitlines()[-1])
        except (IndexError, ValueError) as exc:
            raise AssertionError('missing or invalid probe result') from exc
        assert result['event'] == 'result' and result['ok'] is False
        assert out.read_bytes() == b'GOOD' and set(root.iterdir()) == {cert, key, out}
        server.shutdown()
        print('HTTPS: explicit-trust control OK; default Rust trust rejected self-signed endpoint; destination unchanged')
