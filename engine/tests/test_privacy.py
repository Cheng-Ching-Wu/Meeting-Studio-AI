import subprocess
import sys
import textwrap

# Run in a child interpreter: the guard patches the socket module for the
# whole process, which must not leak into the other tests.
SCRIPT = textwrap.dedent(
    """
    import socket
    from meeting_engine import privacy

    privacy.apply()
    results = []

    def attempt(name, fn):
        try:
            fn()
            results.append(f"{name}=ok")
        except privacy.NetworkBlocked:
            results.append(f"{name}=blocked")
        except OSError:
            results.append(f"{name}=oserror")

    def connect(host):
        s = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
        s.settimeout(0.5)
        try:
            s.connect((host, 9))
        finally:
            s.close()

    attempt("lookup", lambda: socket.getaddrinfo("huggingface.co", 443))
    attempt("remote", lambda: connect("8.8.8.8"))
    attempt("create", lambda: socket.create_connection(("example.com", 80), timeout=0.5))
    attempt("udp", lambda: socket.socket(socket.AF_INET, socket.SOCK_DGRAM).sendto(b"x", ("1.1.1.1", 53)))
    # Loopback still works: refused by nobody listening, not by the guard.
    attempt("loopback", lambda: connect("127.0.0.1"))
    a, b = socket.socketpair()
    a.sendall(b"hi")
    results.append("pair=" + b.recv(2).decode())
    print(" ".join(results))
    """
)


def test_the_engine_cannot_reach_the_network():
    out = subprocess.run([sys.executable, "-c", SCRIPT], capture_output=True, text=True, timeout=60)
    assert out.returncode == 0, out.stderr
    got = dict(item.split("=") for item in out.stdout.split())
    assert got["lookup"] == got["remote"] == got["create"] == got["udp"] == "blocked"
    assert got["loopback"] in ("ok", "oserror")
    assert got["pair"] == "hi"
