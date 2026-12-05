#!/usr/bin/env python3
"""Validate a HEIC file with the system libheif (ctypes) — proves the fixture
is a real, spec-conformant HEIC and not just something our own parser likes."""
import ctypes
import sys


class HeifError(ctypes.Structure):
    _fields_ = [("code", ctypes.c_int), ("subcode", ctypes.c_int), ("message", ctypes.c_char_p)]


def main() -> int:
    path = sys.argv[1]
    lib = ctypes.CDLL("libheif.so.1")
    lib.heif_context_alloc.restype = ctypes.c_void_p
    lib.heif_context_read_from_file.restype = HeifError
    lib.heif_context_read_from_file.argtypes = [ctypes.c_void_p, ctypes.c_char_p, ctypes.c_void_p]
    lib.heif_context_get_primary_image_handle.restype = HeifError
    lib.heif_context_get_primary_image_handle.argtypes = [ctypes.c_void_p, ctypes.POINTER(ctypes.c_void_p)]
    lib.heif_image_handle_get_width.argtypes = [ctypes.c_void_p]
    lib.heif_image_handle_get_width.restype = ctypes.c_int
    lib.heif_image_handle_get_height.argtypes = [ctypes.c_void_p]
    lib.heif_image_handle_get_height.restype = ctypes.c_int
    lib.heif_decode_image.restype = HeifError
    lib.heif_decode_image.argtypes = [
        ctypes.c_void_p, ctypes.POINTER(ctypes.c_void_p), ctypes.c_int, ctypes.c_int, ctypes.c_void_p,
    ]
    lib.heif_image_get_plane_readonly.restype = ctypes.POINTER(ctypes.c_ubyte)
    lib.heif_image_get_plane_readonly.argtypes = [ctypes.c_void_p, ctypes.c_int, ctypes.POINTER(ctypes.c_int)]

    ctx = lib.heif_context_alloc()
    err = lib.heif_context_read_from_file(ctx, path.encode(), None)
    if err.code != 0:
        print(f"read failed: code={err.code} subcode={err.subcode} msg={err.message}")
        return 1
    handle = ctypes.c_void_p()
    err = lib.heif_context_get_primary_image_handle(ctx, ctypes.byref(handle))
    if err.code != 0:
        print(f"primary handle failed: {err.code} {err.message}")
        return 1
    w = lib.heif_image_handle_get_width(handle)
    h = lib.heif_image_handle_get_height(handle)
    img = ctypes.c_void_p()
    err = lib.heif_decode_image(handle, ctypes.byref(img), 1, 11, None)
    if err.code != 0:
        print(f"decode failed: code={err.code} subcode={err.subcode} msg={err.message}")
        return 1
    stride = ctypes.c_int(0)
    lib.heif_image_get_plane_readonly(img, 10, ctypes.byref(stride))
    print(f"OK: libheif decoded {path} -> {w}x{h}, stride={stride.value}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
