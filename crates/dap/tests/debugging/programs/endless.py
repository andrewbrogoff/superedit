# Starts a child, and runs until the debugger ends both. Their connections to the test show when that happens.
import os
import select
import signal
import socket
import subprocess
import sys

# The program must end even though it ignores polite requests to.
signal.signal(signal.SIGTERM, signal.SIG_IGN)
connection = socket.create_connection(("127.0.0.1", int(sys.argv[1])))
if len(sys.argv) == 2:
    connection.sendall(os.getcwd().encode() + b"\n")
    subprocess.Popen([sys.executable, *sys.argv, "child"])
else:
    connection.sendall(b"child-of-debugged-program\n")
turn = 0
# If the test fails to end the program, it ends with the test, because the connection closes.
while not select.select([connection], [], [], 0.01)[0]:
    turn += 1
