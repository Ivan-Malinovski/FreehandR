#!/usr/bin/env python3
"""Verify a two-platform public-preview run. Only --publish can write a release."""

import argparse
import hashlib
import io
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import tempfile
from zipfile import ZipFile

ROOT = Path(__file__).resolve().parents[1]
SOURCE = os.environ.get('FH_GH_REPO', 'Xanawer/FreehandR')


def api(path):
    return subprocess.check_output(['gh', 'api', f'repos/{SOURCE}/{path}'])


def check(condition, message):
    if not condition:
        raise SystemExit(message)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('run_id', type=int)
    parser.add_argument('--publish', action='store_true', help='publish verified installers using the local gh login')
    args = parser.parse_args()
    sha = subprocess.check_output(['git', 'rev-parse', 'HEAD'], cwd=ROOT, text=True).strip()
    version = subprocess.check_output(['bash', '-c', 'source scripts/release-lib.sh; fh_version Cargo.toml'],
                                      cwd=ROOT, text=True).strip()
    check(re.fullmatch(r'\d+\.\d+\.\d+(-r[1-9]\d*)?', version), 'Invalid package version')
    run = f'actions/runs/{args.run_id}'
    info = json.loads(api(run))
    required = {'head_sha': sha, 'head_branch': 'main', 'event': 'workflow_dispatch', 'conclusion': 'success',
                'path': '.github/workflows/release.yml', 'display_title': f'FreehandR {version} (public-preview)'}
    check(all(info.get(k) == v for k, v in required.items()), 'Expected a successful public-preview of this commit')
    destination = json.loads(api('actions/variables/FH_DOWNLOADS_REPO'))['value']
    check(destination == os.environ.get('FH_DOWNLOADS_REPO'), 'Set FH_DOWNLOADS_REPO to the configured downloads repo')
    artifacts = [a for a in json.loads(api(run + '/artifacts'))['artifacts'] if a['name'] == 'preview']
    check(len(artifacts) == 1 and not artifacts[0]['expired'], 'Expected one unexpired preview artifact')
    artifact = artifacts[0]
    data = api(f"actions/artifacts/{artifact['id']}/zip")
    check(artifact['digest'] == 'sha256:' + hashlib.sha256(data).hexdigest(), 'Preview ZIP checksum mismatch')

    # Never reuse a local dist directory, unpack arbitrary paths or execute downloaded code.
    names = [f'freehandr-{version}-linux-x86_64.tar.gz', f'freehand-rust-{version}.dmg']
    with tempfile.TemporaryDirectory() as tmp, ZipFile(io.BytesIO(data)) as archive:
        stage = Path(tmp)
        dist = stage / 'dist'
        dist.mkdir()
        for name in names:
            check(archive.namelist().count(name) == 1, f'Expected one {name}')
            (dist / name).write_bytes(archive.read(name))
        shutil.copy(ROOT / 'Cargo.toml', stage)
        (stage / 'scripts').mkdir()
        for name in ('github-release.sh', 'release-lib.sh'):
            shutil.copy(ROOT / 'scripts' / name, stage / 'scripts')
        publisher = stage / 'scripts/github-release.sh'
        subprocess.run([publisher, 'preview', 'both'], check=True)
        check(archive.read('SHA256SUMS') == (dist / 'SHA256SUMS').read_bytes(), 'Installer checksum mismatch')
        check(json.loads(api('commits/main'))['sha'] == sha, 'Source main changed; rebuild before publishing')
        print(f'Verified {version} from {sha} for {destination}', flush=True)
        if args.publish:
            subprocess.run([publisher, 'public-downloads', 'both'], check=True)


if __name__ == '__main__':
    main()
