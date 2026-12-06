"""Exercise GUI tunnel ownership with an isolated fake OpenSSH executable."""
import json
import os
from pathlib import Path
import selectors
import subprocess
import tempfile
import time
import unittest

ROOT = Path(__file__).resolve().parents[2]


@unittest.skipIf(os.name == "nt", "Executable script fixture uses a Unix shebang")
class StdioTunnelTests(unittest.TestCase):
    def test_inline_prompt_progress_and_pipe_close_reaps_tunnel(self):
        with tempfile.TemporaryDirectory(prefix="gft-stdio-") as tmp:
            directory = Path(tmp)
            ssh = directory / "ssh"
            ssh.write_text("""#!/usr/bin/env python3
import json, os, socket, subprocess, sys, time
from pathlib import Path
args = sys.argv[1:]
if '-O' in args:
    assert args[args.index('-O') + 1] == 'forward'
    Path(os.environ['FIXTURE_PID'] + '.forward').write_text(args[args.index('-L') + 1])
    sys.exit(0)
assert os.environ['SSH_ASKPASS_REQUIRE'] == 'force'
if os.environ.get('FIXTURE_AUTH_FAIL'):
    print('fixture SSH refused', file=sys.stderr)
    sys.exit(255)
if '-N' in args:
    assert 'ControlMaster=yes' in args and 'ControlPersist=no' in args
    control = next(arg for arg in args if arg.startswith('ControlPath='))
    Path(control.split('=', 1)[1].strip('"')).touch()
    request = Path(os.environ['FIXTURE_PID'] + '.forward')
    while not request.exists(): time.sleep(.01)
    address = request.read_text().split(':')
    server = socket.create_server((address[0], int(address[1])))
    Path(os.environ['FIXTURE_PID']).write_text(str(os.getpid()))
    while True: time.sleep(.05)
command = args[-1]
if command == 'uname -s; uname -m':
    reply = subprocess.check_output([os.environ['SSH_ASKPASS'], 'Fixture passphrase:'], text=True)
    assert reply.strip() == 'fixture-passphrase'
    print('Linux\\nx86_64')
elif '--ssh-attach' in command:
    print(json.dumps({'url':'ws://127.0.0.1:12345','protocol':1,'token':'fixture'}))
else: print('installed\\n/fixture/gft')
""")
            ssh.chmod(0o700)
            env = dict(os.environ, PATH=str(directory) + os.pathsep + os.environ['PATH'],
                       FIXTURE_PID=str(directory / "pid"))
            command = [os.environ.get("GRAFFITTY_TEST_CLI", str(ROOT / "target/debug/gft")), "remote", "connect", "--stdio", "fixture"]
            process = subprocess.Popen(command, env=env, stdin=subprocess.PIPE,
                                       stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)
            try:
                with selectors.DefaultSelector() as selector:
                    selector.register(process.stdout, selectors.EVENT_READ)
                    self.assertTrue(selector.select(10), "CLI did not return a handshake")
                self.assertEqual(json.loads(process.stdout.readline())['status'], 'Checking SSH connection…')
                question = json.loads(process.stdout.readline())
                self.assertEqual(question["prompt"], "Fixture passphrase:")
                process.stdin.write(json.dumps({"id": question["id"], "answer": "fixture-passphrase"}) + "\n")
                process.stdin.flush()
                self.assertEqual(json.loads(process.stdout.readline())['status'], 'Preparing remote server…')
                self.assertEqual(json.loads(process.stdout.readline())['status'], 'Opening SSH tunnel…')
                packet = json.loads(process.stdout.readline())
                self.assertEqual(packet['connections'][0]['credential_id'], 'ssh:fixture')
                deadline = time.monotonic() + 5
                while not (directory / 'pid').exists():
                    self.assertLess(time.monotonic(), deadline)
                    time.sleep(.01)
                pid = int((directory / 'pid').read_text())
                process.stdin.close()
                code = process.wait(timeout=5)
                diagnostics = process.stderr.read()
                self.assertEqual(code, 0, diagnostics)
                self.assertNotIn('Reconnecting SSH tunnel', diagnostics)
                with self.assertRaises(ProcessLookupError): os.kill(pid, 0)
            finally:
                if not process.stdin.closed: process.stdin.close()
                try:
                    process.wait(timeout=5)
                except subprocess.TimeoutExpired:
                    process.kill()
                    process.wait()
                process.stdout.close()
                process.stderr.close()
            with subprocess.Popen(command, env=dict(env, FIXTURE_AUTH_FAIL='1'),
                                  stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                                  stderr=subprocess.PIPE, text=True) as failed:
                self.assertNotEqual(failed.wait(timeout=5), 0)
                diagnostics = failed.stderr.read()
                self.assertIn('fixture SSH refused', diagnostics)
                self.assertNotIn('fixture-passphrase', failed.stdout.read() + diagnostics)


if __name__ == '__main__':
    unittest.main()
