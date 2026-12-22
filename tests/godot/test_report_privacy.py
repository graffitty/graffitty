"""Published evidence must not expose the recorder's filesystem identity."""
import json
from pathlib import Path
import sys
import unittest
from unittest.mock import patch

import report_privacy


class ReportPrivacyTest(unittest.TestCase):
    def test_specific_repository_replacement_precedes_home(self):
        with patch.object(report_privacy, 'ROOT', Path('/home/demo/project')), patch.object(Path, 'home', return_value=Path('/home/demo')):
            original = {'repo': '/home/demo/project/tests', 'cache': '/home/demo/.cache', 'relative': 'tests/report.json'}
            result = json.loads(report_privacy.public_text(json.dumps(original)))
            self.assertEqual(result, {'repo': '${REPO}/tests', 'cache': '${HOME}/.cache', 'relative': 'tests/report.json'})

    def test_json_escaped_windows_paths_remain_valid(self):
        with patch.object(report_privacy, 'ROOT', Path(r'C:\Users\demo\project')), patch.object(Path, 'home', return_value=Path(r'C:\Users\demo')):
            result = json.loads(report_privacy.public_text(json.dumps({'path': r'C:\Users\demo\project\tests'})))
            self.assertEqual(result, {'path': '${REPO}\\tests'})

    def test_tilde_paths_hide_private_layout(self):
        with patch.object(report_privacy, 'ROOT', Path('/home/demo/code/app')), patch.object(Path, 'home', return_value=Path('/home/demo')):
            # This checkout keeps its repository-relative part.
            self.assertEqual(report_privacy.public_text('cd ~/code/app/frontends; ls'), 'cd ${REPO}/frontends; ls')
            self.assertEqual(report_privacy.public_text('~/code/app'), '${REPO}')
            # Another checkout or private project hides everything after the home.
            self.assertEqual(report_privacy.public_text('~/code/app-old/x and ~/private/notes'), '${HOME}/... and ${HOME}/...')
            # Tab titles in recorded HTML and JSON-escaped evidence.
            self.assertEqual(
                report_privacy.public_text('[&quot;DELTA&quot;, &quot;~/project/old/frontends/godot/project&quot;]'),
                '[&quot;DELTA&quot;, &quot;${HOME}/...&quot;]',
            )
            result = json.loads(report_privacy.public_text(json.dumps({'titles': ['DELTA', '~/project/old/godot']})))
            self.assertEqual(result, {'titles': ['DELTA', '${HOME}/...']})

    def test_tilde_outside_a_path_start_is_kept(self):
        with patch.object(report_privacy, 'ROOT', Path('/home/demo/code/app')), patch.object(Path, 'home', return_value=Path('/home/demo')):
            for text in ['a~/b', 'x/~/y', '~user/file', 'approx ~5 s', 'https://host/a~/b']:
                self.assertEqual(report_privacy.public_text(text), text)


if __name__ == '__main__':
    unittest.main()
