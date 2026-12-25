"""Check every Mac process that can request a saved credential."""
import pathlib
import plistlib
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import call, patch

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parents[2] / "packaging/macos"))
import check_update_signing as signing


class UpdateSigningTests(unittest.TestCase):
    def test_package_checks_nested_code_once_and_rejects_a_broken_server(self):
        import package_macos

        with tempfile.TemporaryDirectory() as tmp:
            app = pathlib.Path(tmp) / "Graffitty.app"
            tools = app / "Contents/Resources/graffitty/tools"
            tools.mkdir(parents=True)
            server = tools / "gft"
            server.write_bytes(bytes.fromhex("cffaedfe"))
            (tools / "gft-gui").symlink_to(server.name)
            (tools / "README").write_text("data")
            with patch.object(package_macos.subprocess, "run") as verify:
                verify.return_value.returncode = 0
                package_macos.verify_mach_objects(app)
                verify.assert_called_once_with(
                    ["codesign", "--verify", "--strict", str(server)],
                    stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
                )
                verify.return_value.returncode = 1
                with self.assertRaisesRegex(SystemExit, "tools/gft"):
                    package_macos.verify_mach_objects(app)

    def test_the_app_shows_the_version_of_its_gft(self):
        from package_macos import bundle_version

        self.assertEqual(bundle_version("gft 0.0.20\n"), {"CFBundleShortVersionString": "0.0.20", "CFBundleVersion": "20"})
        self.assertEqual(bundle_version("gft 1.2.3-4-gabc1234")["CFBundleShortVersionString"], "1.2.3")
        numbers = [int(bundle_version(f"gft {v}")["CFBundleVersion"]) for v in ("0.0.18", "0.0.20", "0.1.0", "1.0.0")]
        self.assertEqual(numbers, sorted(set(numbers)))
        with self.assertRaises(SystemExit):
            bundle_version("gft unknown")

    def test_each_component_must_satisfy_its_own_previous_rule(self):
        old, new = pathlib.Path("old"), pathlib.Path("new")

        def codesign(path, *options):
            if "--display" in options:
                relative = path.relative_to(path.parts[0])
                return f"Executable={path}\ndesignated => identifier \"{relative}\"\n"
            return ""

        with patch.object(signing, "bundle_id", return_value="com.graffitty.app"), \
                patch.object(signing, "check_microphone") as mic, patch.object(signing, "codesign", side_effect=codesign) as run:
            signing.check_update(old, new)
        self.assertEqual(mic.call_args_list, [call(new)])
        for relative in (".", "Contents/Resources/graffitty/tools/gft"):
            run.assert_any_call(new / relative, "--verify", "--strict", f'-R=identifier "{relative}"')

    def test_only_enabled_audio_input_grants_microphone_access(self):
        for data in (b"", plistlib.dumps({}), plistlib.dumps({signing.AUDIO_INPUT: False})):
            with patch.object(subprocess, "check_output", return_value=data), self.assertRaisesRegex(ValueError, "microphone"):
                signing.check_microphone("fixture")
        with patch.object(subprocess, "check_output", return_value=plistlib.dumps({signing.AUDIO_INPUT: True})):
            signing.check_microphone("fixture")

    def test_another_app_is_rejected(self):
        with patch.object(signing, "bundle_id", side_effect=["com.graffitty.app", "org.example.other"]), self.assertRaises(ValueError):
            signing.check_update(pathlib.Path("old"), pathlib.Path("new"))

    def test_server_failure_is_fatal_even_if_the_app_passes(self):
        def codesign(path, *options):
            if path.name == "gft" and "--verify" in options:
                raise subprocess.CalledProcessError(1, ["codesign"])
            return 'designated => identifier "stable"'

        with patch.object(signing, "check_microphone"), \
                patch.object(signing, "bundle_id", return_value="com.graffitty.app"), \
                patch.object(signing, "codesign", side_effect=codesign), self.assertRaises(subprocess.CalledProcessError):
            signing.check_update(pathlib.Path("old"), pathlib.Path("new"))

    @unittest.skipUnless(sys.platform == "darwin", "requires codesign")
    def test_rejects_a_real_ad_hoc_signature(self):
        with tempfile.TemporaryDirectory() as folder:
            binary = pathlib.Path(folder) / "fixture"
            binary.write_bytes(pathlib.Path("/usr/bin/true").read_bytes())
            binary.chmod(0o700)
            signing.codesign(binary, "--force", "--sign", "-")
            with self.assertRaisesRegex(ValueError, "no stable"):
                signing.requirement(binary)


if __name__ == "__main__":
    unittest.main()
