"""Meeting Studio AI local inference engine.

Runs as a child process of the desktop app and talks JSON lines over stdio
(docs/IPC_PROTOCOL.md). Nothing here opens a network connection on its own:
model files are fetched by the app and loaded from disk.
"""

__version__ = "0.1.0"

# Bump on any incompatible change to message shapes; the app refuses to talk
# to an engine with a different major protocol.
PROTOCOL_VERSION = 1
