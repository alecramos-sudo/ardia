"""Prints the Chromium version the newest release in an appcast shipped: the Chromium Framework's Info.plist inside
that release's update zip, read with HTTP range requests (a few hundred KB, not the whole zip).

  python3 -I scripts/release/shipped-engine.py <appcast.xml> [--exclude <version>]
  python3 -I scripts/release/shipped-engine.py --zip <file or URL>
  python3 -I scripts/release/shipped-engine.py --app-kind <file or URL>

Prints "<version> <build> <Chromium version>" (or the Chromium version alone for --zip, or which Mac app the zip
holds for --app-kind: gpui when its Info.plist has ArdiaMacApp gpui, else react-native). Exits 1 when the feed has no
release, 2 with a message on stderr when the zip or the feed can't be read as expected."""
import http.client
import plistlib
import re
import struct
import sys
import urllib.error
import urllib.request
import xml.etree.ElementTree as tree
import zlib

FRAMEWORK_PLIST = re.compile(r"^[^/]+\.app/Contents/Frameworks/Chromium Framework\.framework/(Versions/[^/]+/)?Resources/Info\.plist$")
APP_PLIST = re.compile(r"^[^/]+\.app/Contents/Info\.plist$")
CHROMIUM_VERSION = re.compile(r"^\d+\.\d+\.\d+\.\d+$")
EOCD = b"PK\x05\x06"
EOCD_SIZE = 22
CENTRAL_ENTRY = b"PK\x01\x02"
CENTRAL_ENTRY_SIZE = 46
LOCAL_HEADER = b"PK\x03\x04"
LOCAL_HEADER_SIZE = 30
MAX_COMMENT = 65535
MAX_READ = 8 * 1024 * 1024
MAX_CENTRAL_DIRECTORY = 32 * 1024 * 1024
MAX_PLIST = 1024 * 1024
MAX_FEED = 16 * 1024 * 1024
MAX_READS = 64


class Unreadable(Exception):
    pass


def fail(message):
    print(f"shipped-engine: {message}", file=sys.stderr)
    sys.exit(2)


class Remote:
    def __init__(self, source):
        self.source = source
        self.reads = 0
        self.local = None if re.match(r"^https?://", source) else open(source, "rb")
        self.size = self._size()

    def _ranged(self, start, length):
        self.reads += 1
        if self.reads > MAX_READS:
            raise Unreadable(f"more than {MAX_READS} range requests to {self.source}")
        end = start + length - 1
        request = urllib.request.Request(self.source, headers={"Range": f"bytes={start}-{end}"})
        try:
            with urllib.request.urlopen(request, timeout=120) as answer:
                if answer.status != 206:
                    raise Unreadable(f"{self.source} answered {answer.status} to a range request, not 206")
                span = answer.headers.get("Content-Range", "")
                match = re.fullmatch(r"bytes (\d+)-(\d+)/(\d+)", span.strip())
                if not match or int(match.group(1)) != start or int(match.group(2)) != end:
                    raise Unreadable(f"{self.source} sent Content-Range '{span}' for bytes {start}-{end}")
                data = answer.read(length + 1)
                return data, int(match.group(3))
        except urllib.error.URLError as problem:
            raise Unreadable(f"couldn't read {self.source}: {problem}") from problem
        except http.client.IncompleteRead as problem:
            raise Unreadable(f"{self.source} cut its answer short for bytes {start}-{end}") from problem
        except (http.client.HTTPException, OSError) as problem:
            raise Unreadable(f"couldn't read {self.source}: {problem!r}") from problem

    def _size(self):
        if self.local:
            self.local.seek(0, 2)
            return self.local.tell()
        _, total = self._ranged(0, 1)
        return total

    def read(self, start, length):
        if length < 0 or start < 0 or start + length > self.size:
            raise Unreadable(f"a read of {length} bytes at {start} runs past the zip's {self.size} bytes")
        if length > MAX_READ:
            raise Unreadable(f"a read of {length} bytes is over the {MAX_READ}-byte cap")
        if length == 0:
            return b""
        if self.local:
            self.local.seek(start)
            data = self.local.read(length)
        else:
            data, _ = self._ranged(start, length)
        if len(data) != length:
            raise Unreadable(f"asked {self.source} for {length} bytes at {start}, got {len(data)}")
        return data


def central_directory(remote):
    if remote.size < EOCD_SIZE:
        raise Unreadable("too short to be a zip")
    tail_length = min(remote.size, MAX_COMMENT + EOCD_SIZE)
    tail = remote.read(remote.size - tail_length, tail_length)
    at = tail.rfind(EOCD)
    if at < 0 or at + EOCD_SIZE > len(tail):
        raise Unreadable("no end of central directory: not a zip")
    _, disk, start_disk, _, entries, size, offset, comment = struct.unpack("<4sHHHHIIH", tail[at:at + EOCD_SIZE])
    if at + EOCD_SIZE + comment != len(tail):
        raise Unreadable("the end of central directory's comment length doesn't match the file")
    if disk != 0 or start_disk != 0:
        raise Unreadable("a multi-disk zip")
    if 0xFFFFFFFF in (size, offset) or entries == 0xFFFF:
        raise Unreadable("a ZIP64 archive: update zips are far below 4 GB, so this isn't one")
    eocd_offset = remote.size - tail_length + at
    if size > MAX_CENTRAL_DIRECTORY or offset + size > eocd_offset:
        raise Unreadable(f"the central directory ({size} bytes at {offset}) doesn't fit before its end record")
    return remote.read(offset, size), entries, offset


def entries(directory, expected, directory_offset):
    at = 0
    count = 0
    while at < len(directory):
        if at + CENTRAL_ENTRY_SIZE > len(directory) or directory[at:at + 4] != CENTRAL_ENTRY:
            raise Unreadable(f"a central directory entry at {at} is cut short or has no signature")
        flags, method = struct.unpack("<HH", directory[at + 8:at + 12])
        compressed, uncompressed = struct.unpack("<II", directory[at + 20:at + 28])
        name_length, extra_length, comment_length = struct.unpack("<HHH", directory[at + 28:at + 34])
        (local_offset,) = struct.unpack("<I", directory[at + 42:at + 46])
        end = at + CENTRAL_ENTRY_SIZE + name_length + extra_length + comment_length
        if end > len(directory):
            raise Unreadable(f"a central directory entry at {at} runs past the directory")
        if 0xFFFFFFFF in (compressed, uncompressed, local_offset):
            raise Unreadable("a ZIP64 entry: update zips are far below 4 GB, so this isn't one")
        if flags & 0x1:
            raise Unreadable("an encrypted entry")
        if local_offset + LOCAL_HEADER_SIZE > directory_offset:
            raise Unreadable(f"an entry's local header at {local_offset} isn't before the central directory")
        name = directory[at + CENTRAL_ENTRY_SIZE:at + CENTRAL_ENTRY_SIZE + name_length].decode("utf-8", "replace")
        yield name, method, compressed, uncompressed, local_offset
        count += 1
        at = end
    if count != expected:
        raise Unreadable(f"the central directory holds {count} entries, its end record says {expected}")


def entry_bytes(remote, method, compressed, uncompressed, local_offset, directory_offset):
    if compressed > MAX_PLIST or uncompressed > MAX_PLIST:
        raise Unreadable(f"the framework's Info.plist entry is {max(compressed, uncompressed)} bytes, over the {MAX_PLIST}-byte cap")
    header = remote.read(local_offset, LOCAL_HEADER_SIZE)
    if header[:4] != LOCAL_HEADER:
        raise Unreadable("a central directory entry points at no local header")
    name_length, extra_length = struct.unpack("<HH", header[26:30])
    start = local_offset + LOCAL_HEADER_SIZE + name_length + extra_length
    if start + compressed > directory_offset:
        raise Unreadable("an entry's data runs into the central directory")
    data = remote.read(start, compressed)
    if method == 0:
        if compressed != uncompressed:
            raise Unreadable("a stored entry whose sizes differ")
        return data
    if method == 8:
        inflater = zlib.decompressobj(-15)
        try:
            out = inflater.decompress(data, MAX_PLIST + 1)
        except zlib.error as problem:
            raise Unreadable(f"the framework's Info.plist doesn't inflate: {problem}") from problem
        if len(out) > MAX_PLIST or inflater.unconsumed_tail or len(out) != uncompressed:
            raise Unreadable("the framework's Info.plist inflates to another size than its entry says")
        return out
    raise Unreadable(f"compression method {method} isn't read here")


def shipped_chromium(source):
    remote = Remote(source)
    directory, expected, directory_offset = central_directory(remote)
    listed = list(entries(directory, expected, directory_offset))
    for name, method, compressed, uncompressed, local_offset in listed:
        if FRAMEWORK_PLIST.match(name):
            try:
                info = plistlib.loads(entry_bytes(remote, method, compressed, uncompressed, local_offset, directory_offset))
            except Exception as problem:
                raise Unreadable(f"the framework's Info.plist doesn't parse: {type(problem).__name__}: {problem}") from problem
            version = info.get("CFBundleShortVersionString") if isinstance(info, dict) else None
            if not isinstance(version, str) or not CHROMIUM_VERSION.fullmatch(version):
                raise Unreadable(f"the framework's version is {version!r}, not a Chromium version")
            return version
    raise Unreadable("the zip holds no Chromium Framework Info.plist")


def app_kind(source):
    remote = Remote(source)
    directory, expected, directory_offset = central_directory(remote)
    apps = [entry for entry in entries(directory, expected, directory_offset) if APP_PLIST.match(entry[0])]
    if len(apps) != 1:
        raise Unreadable(f"the zip holds {len(apps)} apps' Info.plist, not one")
    name, method, compressed, uncompressed, local_offset = apps[0]
    try:
        info = plistlib.loads(entry_bytes(remote, method, compressed, uncompressed, local_offset, directory_offset))
    except Exception as problem:
        raise Unreadable(f"{name} doesn't parse: {type(problem).__name__}: {problem}") from problem
    if not isinstance(info, dict):
        raise Unreadable(f"{name} isn't a dictionary")
    return "gpui" if info.get("ArdiaMacApp") == "gpui" else "react-native"


SPARKLE = "{http://www.andymatuschak.org/xml-namespaces/sparkle}"


def newest_release(feed, exclude):
    with open(feed, "rb") as handle:
        raw = handle.read(MAX_FEED + 1)
    if len(raw) > MAX_FEED:
        raise Unreadable(f"the appcast is over {MAX_FEED} bytes")
    try:
        root = tree.fromstring(raw)
    except tree.ParseError as problem:
        raise Unreadable(f"the appcast doesn't parse as XML: {problem}") from problem
    if root.tag != "rss" or root.find("channel") is None:
        raise Unreadable(f"the appcast's root is <{root.tag}>, not <rss> with a <channel>")
    best = None
    for item in root.iterfind("channel/item"):
        enclosure = item.find("enclosure")
        if enclosure is None:
            continue
        short = (item.findtext(SPARKLE + "shortVersionString") or enclosure.get(SPARKLE + "shortVersionString") or "").strip()
        build = (item.findtext(SPARKLE + "version") or enclosure.get(SPARKLE + "version") or "").strip()
        url = enclosure.get("url", "")
        if not short or not re.fullmatch(r"\d{1,9}", build) or not url.startswith("https://") or short == exclude:
            continue
        row = (int(build), short, url)
        if best is None or row[0] > best[0]:
            best = row
    return best


def main(argv):
    try:
        if len(argv) == 2 and argv[0] == "--zip":
            print(shipped_chromium(argv[1]))
            return
        if len(argv) == 2 and argv[0] == "--app-kind":
            print(app_kind(argv[1]))
            return
        if not argv or len(argv) not in (1, 3) or (len(argv) == 3 and argv[1] != "--exclude"):
            print(__doc__, file=sys.stderr)
            sys.exit(64)
        best = newest_release(argv[0], argv[2] if len(argv) == 3 else "")
        if not best:
            sys.exit(1)
        build, version, url = best
        print(version, build, shipped_chromium(url))
    except Unreadable as problem:
        fail(str(problem))
    except (OSError, struct.error, UnicodeError) as problem:
        fail(f"couldn't read it: {problem}")


if __name__ == "__main__":
    main(sys.argv[1:])
