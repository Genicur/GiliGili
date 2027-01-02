import ctypes
import shutil
import sys
from ctypes import POINTER, byref, c_uint, c_void_p, c_wchar_p
from pathlib import Path
from tempfile import TemporaryDirectory
from zipfile import ZIP_DEFLATED, ZipFile

from .. import ROOT, SCRIPTS, ensure
from ..process import execute


def product(binary, version):
    api = ctypes.WinDLL("version")
    api.GetFileVersionInfoSizeW.argtypes = [c_wchar_p, POINTER(c_uint)]
    api.GetFileVersionInfoSizeW.restype = c_uint
    api.GetFileVersionInfoW.argtypes = [c_wchar_p, c_uint, c_uint, c_void_p]
    api.VerQueryValueW.argtypes = [
        c_void_p,
        c_wchar_p,
        POINTER(c_void_p),
        POINTER(c_uint),
    ]
    path = str(binary)
    size = api.GetFileVersionInfoSizeW(path, None)
    ensure(size, "Missing executable version information")
    data = ctypes.create_string_buffer(size)
    ensure(
        api.GetFileVersionInfoW(path, 0, size, data), "Cannot read executable version"
    )

    def field(name):
        value = c_void_p()
        length = c_uint()
        ok = api.VerQueryValueW(
            data, rf"\StringFileInfo\040904b0\{name}", byref(value), byref(length)
        )
        ensure(ok and value.value and length.value > 1, f"Missing executable {name}")
        return ctypes.wstring_at(value, length.value).rstrip("\0")

    ensure(
        field("ProductVersion") == version,
        f"Executable metadata does not match Cargo version {version}",
    )
    return field("ProductName")


def output(path, extension):
    ensure(path.suffix.lower() == "." + extension, f"Expected .{extension} output")
    path = path.absolute()
    path.parent.mkdir(parents=True, exist_ok=True)
    return path


def portable_zip(payload, path):
    with ZipFile(path, "w", ZIP_DEFLATED) as archive:
        archive.writestr("portable.flag", b"")
        files = ["giligili.exe"] + [
            p.name for p in payload.iterdir() if p.suffix.lower() == ".dll"
        ]
        for name in sorted(files):
            archive.write(payload / name, name)
        for name in ("bin/gili.exe", "bin/giligili.exe"):
            archive.write(payload / "launcher.exe", name)


def bundle(spec, mpv_dir, mingw):
    destination = output(spec.output, "zip")
    ensure(
        destination.name.endswith(".portable.zip"), "Expected .portable.zip output"
    )
    product(spec.binary, spec.version)
    scripts = SCRIPTS / "windows"
    with TemporaryDirectory() as tmp:
        payload = Path(tmp)
        shutil.copyfile(spec.binary, payload / "giligili.exe")
        for library in mpv_dir.iterdir():
            if library.suffix.lower() == ".dll":
                shutil.copyfile(library, payload / library.name)
        shutil.copyfile(mingw / "vulkan-1.dll", payload / "vulkan-1.dll")
        try:
            execute(
                sys.executable,
                "-B",
                "-c",
                "import sys; from pathlib import Path; from tools.packaging.mpv import verify_api; verify_api(Path(sys.argv[1]))",
                payload / "libmpv-2.dll",
                cwd=ROOT,
            )
        except RuntimeError as error:
            raise ValueError(
                "Cannot load packaged libmpv-2.dll with vulkan-1.dll"
            ) from error
        launcher = payload / "launcher.exe"
        execute(
            "rustc",
            scripts / "launcher.rs",
            "--edition=2024",
            "-Copt-level=z",
            "-Cstrip=symbols",
            "-o",
            launcher,
        )
        portable_zip(payload, destination)
