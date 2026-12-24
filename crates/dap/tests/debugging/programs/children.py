import subprocess
import sys

subprocess.run([sys.executable, "-c", "print('from the child')"], check=True)
print("the child has ended")
