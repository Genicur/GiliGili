import unittest
from pathlib import Path
from tempfile import TemporaryDirectory
from unittest.mock import patch
from xml.etree import ElementTree as ET
from zipfile import ZipFile

from tools.packaging import SCRIPTS
from tools.packaging.bundle import Bundle, linux_deps, macos, run, windows


class BundleTests(unittest.TestCase):
    def test_classifies_sonames(self):
        groups = {
            "bundle": [
                "libpulse.so.0",
                "libpulsecommon-15.99.so",
                "libasound.so.2",
                "libxcb-xkb.so.1",
            ],
            "host": [
                "libglib-2.0.so.0",
                "libgobject-2.0.so.0",
                "libgmodule-2.0.so.0",
                "libgio-2.0.so.0",
                "libgthread-2.0.so.0",
                "libGL.so.1",
                "libxcb.so.1",
                "libc.so.6",
                "ld-linux-aarch64.so.1",
                "ld-linux-x86-64.so.2",
            ],
            "forbidden": [
                "libpipewire-0.3.so.0",
                "libjack.so.0",
                "libavcodec.so.62",
                "libass.so.9",
                "libplacebo.so.360",
            ],
        }
        for kind, names in groups.items():
            for name in names:
                self.assertEqual(linux_deps.policy(name), kind, name)
        with self.assertRaises(ValueError):
            linux_deps.policy("libunknown.so.1")

    def test_distribution_preserves_custom_mpv_and_compresses_dmg(self):
        mpv = Path("Frameworks/libmpv.2.dylib")
        dependency = mpv.with_name("libavcodec.dylib")
        self.assertIsNone(macos.strip_command(mpv, mpv))
        self.assertEqual(
            macos.strip_command(dependency, mpv), ["strip", "-x", dependency]
        )
        self.assertEqual(
            macos.installer_config(Path("stage"), Path("GiliGili.app"))["format"],
            "ULMO",
        )

    def test_launch_environment_enables_space_efficient_malloc(self):
        root = ET.parse(SCRIPTS / "macos/Info.plist").getroot()
        self.assertEqual((root.tag, root.get("version")), ("plist", "1.0"))
        self.assertEqual([child.tag for child in root], ["dict"])
        for node in root.iter("dict"):
            keys = set()
            for key, value in zip(node[::2], node[1::2], strict=True):
                self.assertEqual(key.tag, "key")
                self.assertNotIn(key.text, keys)
                keys.add(key.text)
                self.assertNotEqual(value.tag, "key")
        value = root[0]
        for key in ("LSEnvironment", "MallocSpaceEfficient"):
            self.assertEqual(value.tag, "dict")
            value = dict(zip((k.text for k in value[::2]), value[1::2]))[key]
        self.assertEqual((value.tag, value.text), ("string", "1"))

    def test_only_duplicate_rpaths_removed(self):
        data = "cmd LC_RPATH\n path a b (offset 12)\ncmd LC_OTHER\n path a b (offset 12)\ncmd LC_RPATH\n path a b (offset 12)"
        self.assertEqual(macos.duplicate_paths(data), ["a b"])

    def test_windows_portable_zip_layout(self):
        with TemporaryDirectory() as tmp:
            payload = Path(tmp) / "payload"
            payload.mkdir()
            for name in (
                "giligili.exe",
                "libmpv-2.dll",
                "vulkan-1.dll",
                "launcher.exe",
                "notes.txt",
            ):
                (payload / name).write_bytes(name.encode())
            target = Path(tmp) / "out" / "giligili-windows-x64.portable.zip"
            target.parent.mkdir()
            windows.portable_zip(payload, target)
            with ZipFile(target) as archive:
                self.assertEqual(
                    sorted(archive.namelist()),
                    [
                        "bin/gili.exe",
                        "bin/giligili.exe",
                        "giligili.exe",
                        "libmpv-2.dll",
                        "portable.flag",
                        "vulkan-1.dll",
                    ],
                )
                self.assertEqual(archive.read("portable.flag"), b"")
                self.assertEqual(archive.read("bin/gili.exe"), b"launcher.exe")
                self.assertEqual(archive.read("bin/giligili.exe"), b"launcher.exe")
                self.assertEqual(archive.read("giligili.exe"), b"giligili.exe")

    def test_windows_bundle_writes_portable_zip_without_touching_mpv(self):
        def fake_execute(*args, **kwargs):
            if args[0] == "rustc":
                Path(args[args.index("-o") + 1]).write_bytes(b"launcher")

        with TemporaryDirectory() as tmp:
            root = Path(tmp)
            binary = root / "giligili.exe"
            binary.write_bytes(b"app")
            mpv = root / "mpv"
            mpv.mkdir()
            library = mpv / "libmpv-2.dll"
            library.write_bytes(b"mpv")
            mingw = root / "mingw"
            mingw.mkdir()
            (mingw / "vulkan-1.dll").write_bytes(b"vulkan")
            target = root / "out" / "giligili-windows-x64.portable.zip"
            spec = Bundle(binary, target, root, "0.2.0", "0.2.0")
            with (
                patch.object(windows, "product", return_value="GiliGili"),
                patch.object(windows, "execute", side_effect=fake_execute),
            ):
                windows.bundle(spec, mpv, mingw)
            self.assertEqual(library.read_bytes(), b"mpv")
            with ZipFile(target) as archive:
                self.assertEqual(archive.read("giligili.exe"), b"app")
                self.assertEqual(archive.read("libmpv-2.dll"), b"mpv")
                self.assertEqual(archive.read("bin/gili.exe"), b"launcher")

    def test_windows_bundle_accepts_only_portable_zip_output(self):
        for name, message in (
            ("GiliGili-Setup.exe", "Expected .zip output"),
            ("giligili-windows-x64.zip", "Expected .portable.zip output"),
        ):
            with TemporaryDirectory() as tmp:
                spec = Bundle(
                    Path(tmp) / "giligili.exe",
                    Path(tmp) / name,
                    Path(tmp),
                    "1.2.3",
                    "1.2.3",
                )
                with self.assertRaisesRegex(ValueError, message):
                    windows.bundle(spec, Path(tmp), Path(tmp))
                self.assertEqual(list(Path(tmp).glob("*.zip")), [])
                self.assertEqual(list(Path(tmp).glob("*.exe")), [])

    def test_windows_bundle_rejects_msix_argument(self):
        with TemporaryDirectory() as tmp:
            resources = Path(tmp)
            (resources / "release-version").write_text("1.2.3")
            with self.assertRaisesRegex(ValueError, "Unsupported bundle platform"):
                run(
                    [
                        "windows",
                        "giligili.exe",
                        "out.portable.zip",
                        str(resources),
                        "mpv",
                        "mingw",
                        "out.msix",
                    ]
                )
