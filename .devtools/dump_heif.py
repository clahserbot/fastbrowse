#!/usr/bin/env python3
"""Dump the HEIF/HEIC item structure of a file (ISOBMFF boxes)."""
import struct
import sys


class R:
    def __init__(self, data, off=0):
        self.d = data
        self.p = off

    def u8(self):
        v = self.d[self.p]
        self.p += 1
        return v

    def u16(self):
        v = struct.unpack(">H", self.d[self.p:self.p + 2])[0]
        self.p += 2
        return v

    def u32(self):
        v = struct.unpack(">I", self.d[self.p:self.p + 4])[0]
        self.p += 4
        return v

    def u64(self):
        v = struct.unpack(">Q", self.d[self.p:self.p + 8])[0]
        self.p += 8
        return v

    def fourcc(self):
        v = self.d[self.p:self.p + 4]
        self.p += 4
        return v.decode("latin1")

    def cstr(self):
        e = self.d.index(b"\x00", self.p)
        v = self.d[self.p:e]
        self.p = e + 1
        return v.decode("latin1")


def boxes(data, off, end):
    while off + 8 <= end:
        size = struct.unpack(">I", data[off:off + 4])[0]
        typ = data[off + 4:off + 8].decode("latin1")
        hdr = 8
        if size == 1:
            size = struct.unpack(">Q", data[off + 8:off + 16])[0]
            hdr = 16
        elif size == 0:
            size = end - off
        yield typ, off, size, hdr
        off += size


def main():
    data = open(sys.argv[1], "rb").read()
    for typ, off, size, hdr in boxes(data, 0, len(data)):
        print(f"top-level {typ} @{off} size={size}")
        if typ == "ftyp":
            r = R(data, off + 8)
            print(f"   major={r.fourcc()} minor={r.u32()} compat={[r.fourcc() for _ in range((size-16)//4)]}")
        elif typ == "meta":
            meta(data, off + hdr + 4, off + size)
        elif typ == "mdat":
            print(f"   payload {size - hdr} bytes @{off + hdr}")


def meta(data, off, end):
    props = []
    items = {}
    for typ, boff, size, hdr in boxes(data, off, end):
        print(f"  meta/{typ} @{boff} size={size}")
        if typ == "hdlr":
            r = R(data, boff + hdr + 4)
            r.u32()
            print(f"     handler={r.fourcc()}")
        elif typ == "pitm":
            r = R(data, boff + hdr + 4)
            print(f"     primary_item={r.u16()}")
        elif typ == "iinf":
            r = R(data, boff + hdr + 4)
            ver = r.u8()
            r.u8(); r.u8(); r.u8()
            count = r.u16() if ver == 0 else r.u32()
            print(f"     version={ver} entries={count}")
            for ityp, ioff, isize, ihdr in boxes(data, r.p, boff + size):
                r2 = R(data, ioff + ihdr + 4)
                iver = r2.u8()
                r2.u8(); r2.u8(); r2.u8()
                iid = r2.u16() if iver in (0, 1) else r2.u32()
                if iver in (0, 1):
                    r2.u16()
                    itype4 = r2.u16()
                    itype4 = f"{itype4:04x}"
                else:
                    r2.u16()
                    itype4 = r2.fourcc()
                name = r2.cstr() if iver >= 2 else ""
                items[iid] = itype4
                print(f"       infe id={iid} type={itype4!r} name={name!r}")
                r.p = ioff + isize
                r2.p = r.p
                r.p = r.p
        elif typ == "iloc":
            r = R(data, boff + hdr + 4)
            ver = r.u8()
            r.u8(); r.u8(); r.u8()
            osz = r.u8() >> 4
            lsz = r.u8() & 0xF
            bosz = r.u8() >> 4
            r.u8()
            isz = 0
            if ver in (1, 2):
                isz = r.u8() >> 4
            count = r.u16() if ver < 2 else r.u32()
            print(f"     version={ver} offset_size={osz} length_size={lsz} base_offset_size={bosz} index_size={isz} items={count}")
            for _ in range(count):
                iid = r.u16() if ver < 2 else r.u32()
                cm = 0
                if ver in (1, 2):
                    cm = r.u16() & 0xF
                dri = r.u16()
                base = r.u64() if bosz == 8 else (r.u32() if bosz == 4 else 0)
                ec = r.u16()
                exts = []
                for _e in range(ec):
                    if isz:
                        r.u16()
                    eo = int.from_bytes(r.d[r.p:r.p + osz], "big") if osz else 0
                    r.p += osz
                    el = int.from_bytes(r.d[r.p:r.p + lsz], "big") if lsz else 0
                    r.p += lsz
                    exts.append((eo, el))
                print(f"       item {iid} type={items.get(iid,'?')!r} method={cm} base={base} extents={exts[:4]}{'...' if len(exts)>4 else ''}")
        elif typ == "iprp":
            for ptyp, poff, psize, phdr in boxes(data, boff + hdr, boff + size):
                print(f"     iprp/{ptyp}")
                if ptyp == "ipco":
                    idx = 1
                    for ctyp, coff, csize, chdr in boxes(data, poff + phdr, poff + psize):
                        print(f"       prop {idx}: {ctyp} size={csize}")
                        if ctyp == "ispe":
                            r = R(data, coff + chdr + 4)
                            print(f"          size {r.u32()}x{r.u32()}")
                        elif ctyp == "irot":
                            r = R(data, coff + chdr + 4)
                            print(f"          angle={r.u8() & 3} * 90")
                        elif ctyp == "hvcC":
                            raw = data[coff + chdr:coff + csize]
                            print(f"          hvcc len={len(raw)} lengthSizeMinusOne={(raw[21] & 3) + 1} numArrays={raw[22]}")
                            p = 23
                            for _a in range(raw[22]):
                                ntype = raw[p] & 0x3F
                                nnum = struct.unpack(">H", raw[p + 1:p + 3])[0]
                                print(f"          array type={ntype} nals={nnum}")
                                p += 3
                                for _n in range(nnum):
                                    ln = struct.unpack(">H", raw[p:p + 2])[0]
                                    p += 2 + ln
                        props.append((idx, ctyp))
                        idx += 1
                elif ptyp == "ipma":
                    r = R(data, poff + phdr + 4)
                    ver = r.u8()
                    r.u8(); r.u8(); r.u8()
                    count = r.u32()
                    for _ in range(count):
                        iid = r.u16() if ver < 1 else r.u32()
                        ac = r.u8()
                        assoc = []
                        for _a in range(ac):
                            if ver < 1:
                                assoc.append(r.u8() & 0x7F)
                            else:
                                v = r.u16()
                                assoc.append(v & 0x7F)
                        print(f"       item {iid} -> props {assoc}")
        elif typ == "iref":
            r = R(data, boff + hdr + 4)
            ver = r.u8()
            r.u8(); r.u8(); r.u8()
            for _t, ioff, isize, ihdr in boxes(data, r.p, boff + size):
                r2 = R(data, ioff + ihdr + 4)
                if ver == 0:
                    from_id = r2.u16()
                else:
                    from_id = r2.u32()
                n = r2.u16()
                to_ids = [r2.u16() for _ in range(n)]
                print(f"     iref type={_t} from={from_id} to={to_ids}")
        elif typ == "idat":
            print(f"     idat payload {size - hdr} bytes")


if __name__ == "__main__":
    main()
