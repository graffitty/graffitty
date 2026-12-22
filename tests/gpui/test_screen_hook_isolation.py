"""Check that macOS capture hooks stay in the fixture and leave other entries intact."""
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import unittest

HOOK_SOURCE = Path(__file__).with_name("screen_hook.m")

CHILD_PROBE_C = r"""
#include <stdio.h>
#include <stdlib.h>
#include <unistd.h>

int main(void) {
    const char *dyld = getenv("DYLD_INSERT_LIBRARIES");
    printf("child_pid=%d\nchild_dyld=%s\n", getpid(), dyld ? dyld : "<unset>");
    return 0;
}
"""

SUBJECT_C = r"""
#include <spawn.h>
#include <stdio.h>
#include <stdlib.h>
#include <sys/wait.h>
#include <unistd.h>

extern char **environ;

static int run_helper(const char *path, char *const argv[], pid_t *out_pid) {
    pid_t pid = -1;
    int err = posix_spawn(&pid, path, NULL, NULL, argv, environ);
    if (err != 0) {
        return -err;
    }
    if (out_pid) {
        *out_pid = pid;
    }
    int status = 0;
    if (waitpid(pid, &status, 0) < 0) {
        return -1;
    }
    if (!WIFEXITED(status)) {
        return -2;
    }
    return WEXITSTATUS(status);
}

int main(int argc, char **argv) {
    if (argc != 3) {
        fprintf(stderr, "usage: graffitty-gpui <chmod-target> <child-probe>\n");
        return 2;
    }
    const char *dyld = getenv("DYLD_INSERT_LIBRARIES");
    printf("parent_dyld=%s\n", dyld ? dyld : "<unset>");
    fflush(stdout);

    // Only our test executables may load the extra fixture library.
    if (!dyld) {
        char *true_argv[] = {"/usr/bin/true", NULL};
        int true_rc = run_helper("/usr/bin/true", true_argv, NULL);
        printf("true_rc=%d\n", true_rc);

        char *chmod_argv[] = {"/bin/chmod", "600", argv[1], NULL};
        int chmod_rc = run_helper("/bin/chmod", chmod_argv, NULL);
        printf("chmod_rc=%d\n", chmod_rc);
        fflush(stdout);
    }

    char *child_argv[] = {argv[2], NULL};
    pid_t spawned_pid = -1;
    int child_rc = run_helper(argv[2], child_argv, &spawned_pid);
    printf("spawned_pid=%d\nchild_rc=%d\n", (int)spawned_pid, child_rc);
    return 0;
}
"""


@unittest.skipUnless(
    sys.platform == "darwin" and shutil.which("xcrun") and shutil.which("clang"),
    "screen_hook.m requires macOS AppKit/Metal and clang",
)
class ScreenHookIsolationTests(unittest.TestCase):
    def test_screen_hook_is_local_to_the_fixture(self):
        self.check_hook(HOOK_SOURCE)

    @unittest.skipUnless(shutil.which("godot"), "need the Godot extension header")
    def test_window_capture_is_local_to_the_fixture(self):
        self.check_hook(HOOK_SOURCE.with_name("capture_window.m"))

    def check_hook(self, source_file):
        with tempfile.TemporaryDirectory(prefix="gft-hook-iso-", dir="/tmp") as tmp:
            root = Path(tmp).resolve()
            hook = root / "screen_hook.dylib"
            subject = root / "graffitty-gpui"
            child_probe = root / "child_probe"
            chmod_target = root / "probe.json"
            chmod_target.write_text("{}", encoding="utf-8")
            chmod_target.chmod(0o644)

            build_env = {
                k: v
                for k, v in os.environ.items()
                if not k.startswith(("DYLD_", "GRAFFITTY_"))
            }

            if source_file.name == "capture_window.m":
                subprocess.run(["godot", "--headless", "--dump-gdextension-interface"],
                               cwd=root, env=build_env, check=True, timeout=45,
                               stdout=subprocess.DEVNULL)
            subprocess.run(
                [
                    "xcrun",
                    "clang",
                    "-dynamiclib",
                    "-fobjc-arc",
                    "-framework",
                    "AppKit",
                    "-framework",
                    "QuartzCore",
                    "-framework",
                    "Metal",
                    "-framework", "ScreenCaptureKit", "-I", str(root),
                    str(source_file),
                    "-o",
                    str(hook),
                ],
                env=build_env,
                capture_output=True,
                text=True,
                timeout=60,
                check=True,
            )
            for out_path, source in ((subject, SUBJECT_C), (child_probe, CHILD_PROBE_C)):
                compile_res = subprocess.run(
                    ["clang", "-x", "c", "-", "-o", str(out_path)],
                    input=source,
                    env=build_env,
                    capture_output=True,
                    text=True,
                    timeout=30,
                    check=False,
                )
                self.assertEqual(compile_res.returncode, 0, compile_res.stderr)

            other = root / "other.dylib"
            subprocess.run(["clang", "-dynamiclib", "-x", "c", "-", "-o", str(other)],
                           input="void fixture(void) {}", text=True, check=True, env=build_env)
            alias = root / "alias.dylib"
            alias.symlink_to(hook)
            for libraries, expected in [(str(hook), "<unset>"), (f"{alias}:{other}", str(other)),
                                        (f"{other}:{hook}", str(other))]:
                with self.subTest(libraries=libraries):
                    self.check_child(build_env, libraries, expected, subject, chmod_target, child_probe)

    def check_child(self, build_env, libraries, expected, subject, chmod_target, child_probe):
        chmod_target.chmod(0o644)
        run_env = dict(build_env, DYLD_INSERT_LIBRARIES=libraries)
        run = subprocess.run(
            [str(subject), str(chmod_target), str(child_probe)],
            env=run_env,
            capture_output=True,
            text=True,
            timeout=15,
            check=False,
        )
        self.assertEqual(run.returncode, 0, run.stdout + run.stderr)

        fields = {}
        for line in run.stdout.splitlines():
            if "=" in line:
                key, value = line.split("=", 1)
                fields[key] = value

        self.assertEqual(fields.get("parent_dyld"), expected)
        if expected == "<unset>":
            self.assertEqual(fields.get("true_rc"), "0", "signed /usr/bin/true failed under hook")
            self.assertEqual(fields.get("chmod_rc"), "0", "signed /bin/chmod failed under hook")
            self.assertEqual(chmod_target.stat().st_mode & 0o777, 0o600)
        self.assertEqual(fields.get("child_rc"), "0", "descendant process failed")
        self.assertEqual(fields.get("child_dyld"), expected, "descendant inherited hook")
        self.assertEqual(
            fields.get("child_pid"),
            fields.get("spawned_pid"),
            "descendant PID did not match spawned PID",
        )

if __name__ == "__main__":
    unittest.main()
