"""Builds crates/simpleeq-app/data/headphones.txt from the results of AutoEq.

    python scripts/headphones.py [work folder]

Needs git on the PATH and the internet. Only the small text files that are used get downloaded.
Without a work folder a temporary one is used and removed afterwards.

Every line of the data is "model <tab> source <tab> filters". A filter is one 36-bit number written
as six base64 digits, highest first: kind (2 bits: 0 peak, 1 low shelf, 2 high shelf), frequency
in Hz (15), gain in tenths of a dB plus 256 (9), Q in hundredths (10).
"""

import re
import subprocess
import sys
import tempfile
import urllib.parse
from pathlib import Path

REPO = "https://github.com/jaakkopasanen/AutoEq.git"
OUT = Path(__file__).resolve().parent.parent / "crates" / "simpleeq-app" / "data" / "headphones.txt"
SOURCES = ["oratory1990", "crinacle", "Rtings"]  # best first, all others come after these
SHAPES = ["over-ear", "in-ear", "earbud"]
KINDS = {"PK": 0, "LSC": 1, "HSC": 2}
DIGITS = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/"
FILTER = re.compile(r"Filter \d+: ON (\w+) Fc (\S+) Hz Gain (\S+) dB Q (\S+)")
MOST_FILTERS = 10


def git(repo, *args, data=None):
    return subprocess.run(["git", "-C", str(repo), *args], input=data, stdout=subprocess.PIPE, check=True).stdout


def rank(names, name):
    return names.index(name) if name in names else len(names)


def choose(repo):
    """The best result of every model as (name, source, blob)."""
    readme = git(repo, "show", "HEAD:results/README.md").decode("utf-8")
    links = re.findall(r"\]\(\./(.+)\)\s*$", readme, re.MULTILINE)
    recommended = {"results/" + urllib.parse.unquote(link) for link in links}

    best = {}
    for row in git(repo, "ls-tree", "-r", "-z", "HEAD", "results").decode("utf-8").split("\0"):
        if not row.endswith(" ParametricEQ.txt"):
            continue
        info, path = row.split("\t", 1)
        _, source, rig, name, _ = path.split("/")
        shape = rig.rsplit(" ", 1)[-1]
        folder = path.rsplit("/", 1)[0]
        order = (rank(SOURCES, source), folder not in recommended, rank(SHAPES, shape), path)
        key = re.sub(r"[\s-]", "", name).casefold()
        if key not in best or order < best[key][0]:
            best[key] = (order, name, source, info.split()[2])
    return [entry[1:] for entry in best.values()]


def read_blobs(repo, blobs):
    """Downloads all blobs in one request, then reads them."""
    listing = "".join(blob + "\n" for blob in blobs).encode()
    git(repo, "-c", "fetch.negotiationAlgorithm=noop", "fetch", "origin", "--no-tags", "--no-write-fetch-head",
        "--filter=blob:none", "--stdin", data=listing)
    raw, at, texts = git(repo, "cat-file", "--batch", data=listing), 0, []
    for _ in blobs:
        start = raw.index(b"\n", at) + 1
        end = start + int(raw[at:start].split()[2])
        texts.append(raw[start:end].decode("utf-8"))
        at = end + 1
    return texts


def pack(text):
    out = ""
    for kind, freq, gain, q in FILTER.findall(text)[:MOST_FILTERS]:
        freq, gain, q = round(float(freq)), round(float(gain) * 10), round(float(q) * 100)
        if gain == 0:
            continue
        if not (10 <= freq <= 22_000 and abs(gain) <= 255 and 10 <= q <= 1023):
            raise ValueError(f"out of range: {kind} {freq} Hz {gain / 10} dB Q {q / 100}")
        number = KINDS[kind] << 34 | freq << 19 | gain + 256 << 10 | q
        out += "".join(DIGITS[number >> shift & 63] for shift in range(30, -1, -6))
    return out


def build(work):
    repo = work / "autoeq"
    if not repo.exists():
        subprocess.run(["git", "clone", "--depth", "1", "--filter=blob:none", "--no-checkout", REPO, str(repo)],
                       check=True)
    version = git(repo, "log", "-1", "--format=%h of %cs").decode().strip()
    owner = re.search(r"^Copyright.*$", git(repo, "show", "HEAD:LICENSE").decode("utf-8"), re.MULTILINE)[0]

    models = choose(repo)
    texts = read_blobs(repo, [blob for _, _, blob in models])
    rows = [(name, source, pack(text)) for (name, source, _), text in zip(models, texts)]
    rows = sorted((row for row in rows if row[2]), key=lambda row: row[0].lower())

    # The licence is the one of the AutoEq code. Its wiki says that the results have no clear licence.
    head = (f"# From AutoEq {version} (code: MIT License, {owner}). "
            "The measurements belong to the people who made them. Made by scripts/headphones.py.\n")
    data = (head + "".join("\t".join(row) + "\n" for row in rows)).encode("utf-8")
    OUT.parent.mkdir(parents=True, exist_ok=True)
    OUT.write_bytes(data)
    print(f"{len(rows)} models, {len(data)} bytes, {OUT}")


if __name__ == "__main__":
    if len(sys.argv) > 1:
        build(Path(sys.argv[1]).resolve())
    else:
        with tempfile.TemporaryDirectory(ignore_cleanup_errors=True) as folder:
            build(Path(folder))
