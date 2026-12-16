"""Reassemble an unchanged Web export from the original release runtime."""
from hashlib import sha256
from pathlib import Path
from zipfile import ZipFile
import argparse

parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument("template", type=Path, help="Godot 4.6.3 web_nothreads_release.zip")
parser.add_argument("output", type=Path, help="A new directory")
args = parser.parse_args()
root = Path(__file__).parent / "fixtures" / "sdk-preview-1"
files = {}
with ZipFile(args.template) as runtime:
    for line in (root / "web.sha256").read_text().splitlines():
        digest, filename = line.split()
        packaged = root / "godot" / filename
        data = (packaged.read_bytes() if packaged.exists()
                else runtime.read(filename.replace("index.", "godot.", 1)))
        if sha256(data).hexdigest() != digest:
            parser.error(f"Unexpected bytes for {filename}. Check the template version.")
        files[filename] = data

args.output.mkdir(parents=True)
for filename, data in files.items():
    (args.output / filename).write_bytes(data)
