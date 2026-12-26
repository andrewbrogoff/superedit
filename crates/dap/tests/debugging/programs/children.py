# Starts a process. The debugger must not make it wait for that.
import subprocess
import sys

subprocess.run([sys.executable, "-c", "import os; print('from the child', os.environ.get('CHILD_SAYS'))"], check=True)
print("the child has ended")
