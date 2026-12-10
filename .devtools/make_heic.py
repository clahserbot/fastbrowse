#!/usr/bin/env python3
"""Build a minimal, spec-conformant HEIC file (ISOBMFF/HEIF) around an HEVC image.

Used to validate the HEIF container parser in src/media/heif.rs without
depending on a HEIC encoder being installed on the machine.

    python3 make_heic.py <in.png> <out.heic> [--rotate N] [--mirror] [--compact]

`--rotate` adds the `irot` property (N quarter turns counter-clockwise),
`--mirror` adds `imir` (mirrored about the vertical axis). `--compact` writes
those two properties without their version/flags header, the way several
encoders (WhatsApp, for one) write them.
"""
import struct
import subprocess
import sys


def box(btype: bytes, payload: bytes) -> bytes:
    return struct.pack(">I", 8 + len(payload)) + btype + payload


def full_box(btype: bytes, version: int, flags: int, payload: bytes) -> bytes:
    return box(btype, struct.pack(">B", version) + struct.pack(">I", flags)[1:] + payload)


def split_annexb(data: bytes):
    """Split an Annex-B byte stream into NAL units."""
    starts = []
    i = 0
    while True:
        j = data.find(b"\x00\x00\x01", i)
        if j < 0:
            break
        starts.append(j)
        i = j + 3
    nals = []
    for k, p in enumerate(starts):
        end = starts[k + 1] if k + 1 < len(starts) else len(data)
        nals.append(data[p + 3:end])
    return nals


def build_hvcC(vps: bytes, sps: bytes, pps: bytes, length_size: int = 4) -> bytes:
    out = bytearray()
    out += bytes([1])                      # configurationVersion
    out += bytes([0x01])                   # profile_space=0, tier=0, profile_idc=1 (Main)
    out += struct.pack(">I", 0x60000000)   # general_profile_compatibility_flags
    out += b"\x00" * 6                     # general_constraint_indicator_flags (48 bit)
    out += bytes([93])                     # general_level_idc (level 3.1)
    out += struct.pack(">H", 0xF000)       # reserved + min_spatial_segmentation_idc
    out += bytes([0xFC])                   # reserved + parallelismType
    out += bytes([0xFC | 1])               # reserved + chromaFormat (4:2:0)
    out += bytes([0xF8])                   # reserved + bitDepthLumaMinus8
    out += bytes([0xF8])                   # reserved + bitDepthChromaMinus8
    out += struct.pack(">H", 0)            # avgFrameRate
    out += bytes([0b00_001_0_11])          # cfr, temporalLayers, nested, lengthSizeMinusOne
    out += bytes([3])                      # numOfArrays
    for ntype, nal in ((32, vps), (33, sps), (34, pps)):
        out += bytes([0x80 | ntype])       # array_completeness + NAL_unit_type
        out += struct.pack(">H", 1)        # numNalus
        out += struct.pack(">H", len(nal))  # nalUnitLength
        out += nal
    return bytes(out)


def main() -> int:
    args = sys.argv[1:]
    rotate = 0
    mirror = 0
    compact = False
    positional = []
    i = 0
    while i < len(args):
        if args[i] == "--rotate":
            rotate = int(args[i + 1]) & 3
            i += 2
        elif args[i] == "--mirror":
            mirror = 1
            i += 1
        elif args[i] == "--compact":
            compact = True
            i += 1
        else:
            positional.append(args[i])
            i += 1
    src, dst = positional[0], positional[1]
    raw = subprocess.run(
        [
            "ffmpeg", "-hide_banner", "-loglevel", "error", "-i", src,
            "-frames:v", "1", "-c:v", "libx265", "-x265-params",
            "log-level=none:pools=1:repeat-headers=1", "-f", "hevc", "-",
        ],
        check=True, capture_output=True,
    ).stdout
    nals = split_annexb(raw)
    vps = sps = pps = None
    slices = []
    for nal in nals:
        if not nal:
            continue
        ntype = (nal[0] >> 1) & 0x3F
        if ntype == 32:
            vps = nal
        elif ntype == 33:
            sps = nal
        elif ntype == 34:
            pps = nal
        else:
            slices.append(nal)
    if not (vps and sps and pps and slices):
        print("could not split the HEVC stream", file=sys.stderr)
        return 1

    payload = b"".join(struct.pack(">I", len(s)) + s for s in slices)
    hvcc = build_hvcC(vps, sps, pps)

    hdlr = full_box(b"hdlr", 0, 0, struct.pack(">I", 0) + b"pict" + b"\x00" * 12 + b"\x00")
    pitm = full_box(b"pitm", 0, 0, struct.pack(">H", 1))

    def make_iloc(offset: int, length: int) -> bytes:
        return full_box(
            b"iloc", 0, 0,
            bytes([(4 << 4) | 4, 0x00])
            + struct.pack(">H", 1)
            + struct.pack(">H", 1)          # item_ID
            + struct.pack(">H", 0)          # data_reference_index
            + struct.pack(">H", 1)          # extent_count
            + struct.pack(">I", offset)
            + struct.pack(">I", length),
        )

    infe = full_box(b"infe", 2, 0, struct.pack(">H", 1) + struct.pack(">H", 0) + b"hvc1" + b"\x00")
    iinf = full_box(b"iinf", 0, 0, struct.pack(">H", 1) + infe)
    with open(src, "rb") as fh:
        png = fh.read(24)
    width, height = struct.unpack(">II", png[16:24])
    ispe = full_box(b"ispe", 0, 0, struct.pack(">II", width, height))
    # Every property in the `ipco` box is a box of its own, and the box
    # itself is a FullBox.
    props = box(b"hvcC", hvcc) + box(b"ispe", ispe[8:])
    assoc = [0x81, 0x02]
    next_index = 3
    if rotate:
        # `irot` is a FullBox by the spec, but the compact form (angle only)
        # is what several encoders write.
        props += (box(b"irot", bytes([rotate])) if compact
                  else full_box(b"irot", 0, 0, bytes([rotate])))
        assoc.append(next_index)
        next_index += 1
    if mirror:
        props += (box(b"imir", bytes([1])) if compact
                  else full_box(b"imir", 0, 0, bytes([1])))
        assoc.append(next_index)
        next_index += 1
    ipco = full_box(b"ipco", 0, 0, props)
    ipma = full_box(
        b"ipma", 0, 0,
        struct.pack(">I", 1)               # entry_count
        + struct.pack(">H", 1)             # item_ID
        + bytes([len(assoc)])              # association_count
        + bytes(assoc),                    # essential|1 (hvcC), 2 (ispe), ...
    )
    iprp = box(b"iprp", ipco + ipma)

    ftyp = box(b"ftyp", b"heic" + struct.pack(">I", 0) + b"heic" + b"mif1" + b"heix")

    # Two passes: the iloc offset depends on the size of the meta box, which
    # depends on the iloc payload (whose size does not depend on the offset).
    meta = full_box(b"meta", 0, 0, hdlr + pitm + make_iloc(0, len(payload)) + iinf + iprp)
    offset = len(ftyp) + len(meta) + 8  # + mdat header
    meta = full_box(b"meta", 0, 0, hdlr + pitm + make_iloc(offset, len(payload)) + iinf + iprp)
    assert len(meta) == len(full_box(b"meta", 0, 0, hdlr + pitm + make_iloc(0, len(payload)) + iinf + iprp))

    with open(dst, "wb") as fh:
        fh.write(ftyp)
        fh.write(meta)
        fh.write(box(b"mdat", payload))
    print(f"wrote {dst}: {len(ftyp) + len(meta) + 8 + len(payload)} bytes, payload {len(payload)}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
