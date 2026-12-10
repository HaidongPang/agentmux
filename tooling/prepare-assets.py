"""Prepare the generated web assets embedded by the Rust build."""

import base64
import hashlib
import io
from pathlib import Path
import subprocess
import tarfile
import urllib.request


ROOT = Path(__file__).resolve().parent.parent
REDOC_VERSION = "3.3.0"
REDOC_INTEGRITY = (
    "43NYwRMVq8I9W5pnEO1jNFst+1DNLDnRRxQpLP73gzz1vJfS361M8N0nL/"
    "Zy3tGgW1FEnFsdj8MX29GJdkJw6w=="
)


def prepare_redoc():
    assets = ROOT / "crates" / "rest" / "assets" / "redoc"
    url = f"https://registry.npmjs.org/redoc/-/redoc-{REDOC_VERSION}.tgz"
    with urllib.request.urlopen(url, timeout=60) as response:
        archive = response.read()
    integrity = base64.b64encode(hashlib.sha512(archive).digest()).decode("ascii")
    if integrity != REDOC_INTEGRITY:
        raise ValueError(f"Integrity check failed for Redoc {REDOC_VERSION}")

    with tarfile.open(fileobj=io.BytesIO(archive), mode="r:gz") as package:
        with package.extractfile("package/bundles/redoc.standalone.js") as entry:
            script = entry.read()

    for name in ("logo-mini.svg", "logo-mini-full.svg"):
        remote = f"https://cdn.redoc.ly/redoc/{name}".encode("ascii")
        if script.count(remote) != 1:
            raise ValueError(f"Expected one Redoc reference to {name}")
        image = base64.b64encode((assets / name).read_bytes())
        script = script.replace(remote, b"data:image/svg+xml;base64," + image)

    (assets / "redoc.standalone.js").write_bytes(script)


def main():
    subprocess.run(
        ["npm", "ci", "--prefix", "mcp-app", "--no-audit", "--no-fund"],
        cwd=ROOT,
        check=True,
    )
    subprocess.run(["npm", "run", "--prefix", "mcp-app", "build"], cwd=ROOT, check=True)
    prepare_redoc()


if __name__ == "__main__":
    main()
