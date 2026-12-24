# Runs until the debugger ends it. The connection to the test shows when that happens.
import os
import select
import signal
import socket
import sys

# The program must end even though it ignores polite requests to.
signal.signal(signal.SIGTERM, signal.SIG_IGN)
connection = socket.create_connection(("127.0.0.1", int(sys.argv[1])))
connection.sendall(os.getcwd().encode() + b"\n")
turn = 0
# If the test fails to end the program, it ends with the test, because the connection closes.
while not select.select([connection], [], [], 0.01)[0]:
    turn += 1
