"""Starts superedit, waits until it shows code in colour, and takes a picture of the whole screen.

Usage: python3 ci/picture.py PROGRAM PICTURE.png
Each system has its own way to take a picture. Linux needs ImageMagick for it.
"""

import os
import platform
import subprocess
import sys
import time

program, picture = sys.argv[1:]

POWERSHELL = f"""
Add-Type -AssemblyName System.Drawing, System.Windows.Forms
$screen = [System.Windows.Forms.Screen]::PrimaryScreen.Bounds
$picture = New-Object System.Drawing.Bitmap $screen.Width, $screen.Height
[System.Drawing.Graphics]::FromImage($picture).CopyFromScreen($screen.Location, [System.Drawing.Point]::Empty, $screen.Size)
$picture.Save("{picture}")
"""

COMMANDS = {
    "Linux": ["import", "-window", "root", picture],
    "Darwin": ["screencapture", "-x", picture],
    "Windows": ["powershell", "-Command", POWERSHELL],
}

with subprocess.Popen([os.path.abspath(program), "--smoke"], stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True) as superedit:
    for line in superedit.stdout:
        if line.strip() == "in colour" and not superedit.stdin.closed:
            time.sleep(1)  # The program is done with the drawing, but the system may not have shown it yet.
            subprocess.run(COMMANDS[platform.system()], check=True)
            if superedit.poll() is None:
                superedit.stdin.close()  # This closes the window.
    if not superedit.stdin.closed:
        sys.exit("superedit ended by itself, so there is no picture of it")
if os.path.getsize(picture) < 10_000:  # A screen of a single colour takes some hundred bytes, one with code far more.
    sys.exit(f"{picture} is empty: superedit has drawn its window, but the screen did not show it")
sys.exit(superedit.returncode)
