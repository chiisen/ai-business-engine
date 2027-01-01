"""驗證本次工作流程的必要檢查，摘要只列固定名稱及結果。"""

import json
import os
import re
import sys
import unittest
from pathlib import Path


def failures(sha, evidence):
    if not re.fullmatch('[0-9a-f]{40}', sha):
        return ['SHA']
    errors = []
    for name in ('check', 'database', 'scans', 'matrix'):
        job = evidence.get(name, {})
        if job.get('result') != 'success':
            errors.append(name)
        if job.get('outputs', {}).get('sha') != sha:
            errors.append(f'{name} SHA')
    scans = evidence.get('scans', {}).get('outputs', {})
    for name in ('root', 'template', 'web', 'secrets_scan'):
        if scans.get(name) != 'success':
            errors.append(name)
    return errors


class GateTest(unittest.TestCase):
    def test_required_evidence(self):
        sha = 'a' * 40
        jobs = {name: dict(result='success', outputs=dict(sha=sha))
                for name in ('check', 'database', 'scans', 'matrix')}
        scans = jobs['scans']['outputs']
        scans.update(root='success', template='success', web='success', secrets_scan='success')
        self.assertEqual(failures(sha, jobs), [])
        for name in ('root', 'template', 'web', 'secrets_scan'):
            scans[name] = 'failure'
            self.assertEqual(failures(sha, jobs), [name])
            del scans[name]
            self.assertEqual(failures(sha, jobs), [name])
            scans[name] = 'success'
        for name, job in jobs.items():
            job['outputs']['sha'] = 'b' * 40
            self.assertEqual(failures(sha, jobs), [f'{name} SHA'])
            job['outputs']['sha'] = sha
            job['result'] = 'skipped'
            self.assertEqual(failures(sha, jobs), [name])
            job['result'] = 'success'
        self.assertTrue(failures(sha, {}))


if __name__ == '__main__':
    if sys.argv[1:] == ['--self-test']:
        unittest.main(argv=sys.argv[:1])
    sha = os.environ['GITHUB_SHA']
    errors = failures(sha, json.loads(os.environ['EVIDENCE']))
    url = '{GITHUB_SERVER_URL}/{GITHUB_REPOSITORY}/actions/runs/{GITHUB_RUN_ID}/attempts/{GITHUB_RUN_ATTEMPT}'
    result = 'Blocked: ' + ', '.join(errors) if errors else 'Passed'
    with Path(os.environ['GITHUB_STEP_SUMMARY']).open('a', encoding='utf-8') as summary:
        print(f'[{sha}]({url.format_map(os.environ)}) {result}', file=summary)
    sys.exit(1 if errors else 0)
