"""Writes down the licences of all libraries that are part of superedit, in the words that each library brings along.

Usage: python3 packaging/licences.py LICENCES.txt
Ready-made tools put the usual words of a licence where they do not recognise a file, without the names of the authors.
It fails if a library has a licence that is not in ACCEPTED, or if only the MIT licence allows it and its text is missing. That licence
asks for the names of the authors. `notices` has the texts that stand in the repository of a library and not in what it publishes. Each
file is named after the repository.
"""

import json
import pathlib
import re
import subprocess
import sys

# All of these may be used in a program under the GPL 3.0 or later.
ACCEPTED = {
    "0BSD", "Apache-2.0", "Apache-2.0 WITH LLVM-exception", "BSD-2-Clause", "BSD-3-Clause", "BSL-1.0", "CC0-1.0", "GPL-3.0-or-later",
    "ISC", "MIT", "MIT-0", "MPL-2.0", "Unicode-3.0", "Unlicense", "Zlib",
}  # fmt: skip
SYSTEMS = ["x86_64-unknown-linux-gnu", "aarch64-unknown-linux-gnu", "x86_64-apple-darwin", "aarch64-apple-darwin", "x86_64-pc-windows-msvc"]
NOTICES = pathlib.Path(__file__).parent / "notices"
LICENCE_FILE = re.compile(r"(un)?licen[cs]e|copying|copyright|notice|authors", re.IGNORECASE)


def is_accepted(expression):
    """Whether we may use a library with an expression such as `(MIT OR Apache-2.0) AND Unicode-3.0`. `/` is an old way to write OR."""
    expression = re.sub(r"\s*/\s*", " OR ", expression)
    names = re.findall(r"[\w.+-]+(?: WITH [\w.-]+)?", expression)
    for name in {name for name in names if name not in ("AND", "OR")}:
        expression = re.sub(rf"(?<![\w.+-]){re.escape(name)}(?! WITH|[\w.+-])", str(name in ACCEPTED), expression)
    assert re.fullmatch(r"(True|False|AND|OR|[() ])+", expression), expression
    return eval(expression.replace("AND", "and").replace("OR", "or"))


def libraries(system):
    """All packages that end up in the program on this system. Tests and what only builds the program do not."""
    command = ["cargo", "metadata", "--locked", "--format-version=1", f"--filter-platform={system}"]
    data = json.loads(subprocess.run(command, check=True, stdout=subprocess.PIPE).stdout)
    packages = {package["id"]: package for package in data["packages"]}
    needs = {
        node["id"]: [need["pkg"] for need in node["deps"] if any(kind["kind"] is None for kind in need["dep_kinds"])]
        for node in data["resolve"]["nodes"]
    }
    found = {}
    waiting = [identity for identity, package in packages.items() if package["name"] == "superedit"]
    while waiting:
        identity = waiting.pop()
        if identity not in found:
            found[identity] = packages[identity]
            waiting += needs[identity]
    return found


def main():
    found = {}
    for system in SYSTEMS:
        found |= libraries(system)
    refused = []
    silent = []
    users = {}  # Many libraries bring the same text, which is written down once.
    for package in sorted(found.values(), key=lambda package: (package["name"], package["version"])):
        if package["source"] is None:
            continue  # One of our own.
        if not is_accepted(package["license"] or "none"):
            refused.append(f"{package['name']}: {package['license']}")
        folder = pathlib.Path(package["manifest_path"]).parent
        files = [file for file in sorted(folder.iterdir()) if LICENCE_FILE.match(file.name) and file.is_file()]
        if package["license_file"] and (folder / package["license_file"]).resolve() not in [file.resolve() for file in files]:
            files.append(folder / package["license_file"])
        repository = (package["repository"] or "").removesuffix(".git").rstrip("/")
        notice = NOTICES / f"{repository.split('/')[-1]}.txt"
        if not files and notice.is_file():
            files = [notice]
        if not files and package["license"] == "MIT":
            silent.append(package["name"])
        texts = [file.read_text(errors="replace").strip() for file in files]
        for text in texts or [f"It brings no text of its own. Its authors: {', '.join(package['authors']) or 'not named'}"]:
            users.setdefault(text, []).append(f"{package['name']} {package['version']} ({package['license']}) {repository}")
    if refused:
        sys.exit("Look at these licences first: " + "; ".join(refused))
    if silent:
        sys.exit(f"Put the licences of these into {NOTICES}: " + ", ".join(silent))
    with open(sys.argv[1], "w", encoding="utf-8") as output:
        output.write("superedit is made with the libraries below. Each text stands under the names of those that bring it.\n")
        for text, names in users.items():
            output.write("\n" + "=" * 100 + "\n" + "\n".join(names) + "\n\n" + text + "\n")


main()
