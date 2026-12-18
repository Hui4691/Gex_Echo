import json
import os
import pathlib
import socketserver
import sys
import threading

MAX_INPUT = 3 * 1024 * 1024
CONNECTION_TIMEOUT = 5.0
POLL_INTERVAL = 0.02


class _RequestHandler(socketserver.BaseRequestHandler):
    def handle(self):
        self.request.settimeout(CONNECTION_TIMEOUT)
        with self.request.makefile("rb") as reader:
            line = reader.readline(MAX_INPUT + 1)

        if len(line) > MAX_INPUT or not line.endswith(b"\n"):
            raise ValueError("invalid request line")

        try:
            request = json.loads(line.decode("utf-8"))
        except (UnicodeDecodeError, json.JSONDecodeError) as exc:
            raise ValueError("invalid JSON request") from exc

        if not isinstance(request, dict):
            raise TypeError("request must be a JSON object")

        result = self.server.respond(request)

        if result is not None and not isinstance(result, str):
            raise TypeError("respond must return str or None")

        response = json.dumps(result, ensure_ascii=False).encode("utf-8") + b"\n"
        self.request.sendall(response)


class _Server(socketserver.UnixStreamServer):
    allow_reuse_address = False

    def __init__(self, path, respond):
        self._socket_path = os.fspath(path)
        self.respond = respond
        self.callback_error = None
        self._created_socket = None
        try:
            super().__init__(self._socket_path, _RequestHandler)
        except BaseException:
            self.server_close()
            self._unlink_owned()
            raise

    def server_bind(self):
        super().server_bind()
        self._created_socket = os.lstat(self._socket_path)
        os.chmod(self._socket_path, 0o600)

    def handle_error(self, request, client_address):
        if self.callback_error is None:
            self.callback_error = sys.exception()

    def _unlink_owned(self):
        if not self._created_socket:
            return
        try:
            if os.path.samestat(self._created_socket, os.lstat(self._socket_path)):
                os.unlink(self._socket_path)
        except FileNotFoundError:
            pass


def serve(stack, path, respond):
    path = pathlib.Path(path)
    if os.path.lexists(path):
        raise FileExistsError(f"path already exists: {path}")

    server = _Server(path, respond)
    thread = threading.Thread(
        target=server.serve_forever,
        kwargs={"poll_interval": POLL_INTERVAL},
        name="endpoint-server",
        daemon=True,
    )
    started = False

    def stop():
        try:
            if started:
                server.shutdown()
                thread.join()
        finally:
            try:
                server.server_close()
            finally:
                server._unlink_owned()
        if server.callback_error is not None:
            raise server.callback_error

    stack.callback(stop)
    thread.start()
    started = True
