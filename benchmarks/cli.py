"""Compare released CLI processes, not LLM providers. See README.md for reproduction steps."""
import csv
import json
import math
import os
import platform
import statistics
import subprocess
import sys
import tempfile
import threading
from http.server import BaseHTTPRequestHandler, HTTPServer
from pathlib import Path

CASES = ('version', 'new', 'resume_bash', 'export')
TRIALS = 30
WARMUPS = 4
FIRST = 'Ready to read.'
LAST = 'The value is 42.'


class Responses(BaseHTTPRequestHandler):
    """Each pair member gets the same three streamed Responses API results, without delays."""
    def log_message(self, *args):
        pass

    def do_POST(self):
        body = json.loads(self.rfile.read(int(self.headers['Content-Length'])))
        index = len(self.server.requests)
        self.server.requests.append(body)
        if index == 1:
            item = dict(type='function_call', id='fc_1', call_id='call_1', name='bash',
                        arguments=json.dumps(dict(description='Read the value', command='cat value.txt')))
        else:
            content = dict(type='output_text', text=FIRST if index == 0 else LAST, annotations=[])
            item = dict(type='message', id=f'msg_{index}', role='assistant', status='completed', content=[content])
        response = dict(id=f'resp_{index}', status='completed', model='gpt-6.1-sol', output=[],
                        usage=dict(input_tokens=1000, output_tokens=50))
        events = []
        if item['type'] == 'message':
            events.append(dict(type='response.output_text.delta', output_index=0, delta=content['text']))
        events.append(dict(type='response.output_item.done', output_index=0, item=item))
        events.append(dict(type='response.completed', response=response))
        payload = ''.join(f'data: {json.dumps(event)}\n\n' for event in events).encode()
        self.send_response(200)
        self.send_header('Content-Type', 'text/event-stream')
        self.send_header('Content-Length', str(len(payload)))
        self.end_headers()
        self.wfile.write(payload)


def trial(server, work, name, binary):
    server.requests = []
    timings = {}
    with tempfile.TemporaryDirectory() as tmp:
        root = Path(tmp)
        home, project = root / 'profile', root / 'project'
        home.mkdir(mode=0o700)
        project.mkdir()
        (project / 'value.txt').write_text('42\n')
        config = dict(provider='openai-responses', api_base=f'http://127.0.0.1:{server.server_port}/v1',
                      auth='none', session_titles='off', model='gpt-6.1-sol')
        (home / 'config.json').write_text(json.dumps(config))
        env = dict(HOME=tmp, FREEHAND_HOME=str(home), PATH='/usr/bin:/bin', LANG='C.UTF-8', TERM='dumb', NO_COLOR='1')

        def run(case, *args):
            result = subprocess.run([work / 'measure', binary, *args], env=env, cwd=project, timeout=20,
                                    stdin=subprocess.DEVNULL, text=True, capture_output=True)
            if result.returncode:
                raise RuntimeError(f'{name} {case} failed: {result.stderr[-600:]}')
            marker, ms, kib = result.stderr.splitlines()[-1].split()
            if marker != 'METRICS' or int(kib) <= 0:
                raise ValueError('missing measurement')
            timings[case] = (float(ms), int(kib))
            return result.stdout.strip()

        version = run('version', '--version')
        if version != 'freehand ' + ('0.1.5-r1' if name == 'FreehandR' else '0.1.5'):
            raise ValueError(version)
        if run('new', '-p', 'Get ready.') != FIRST or len(server.requests) != 1:
            raise ValueError('unexpected first reply')
        session, = (home / 'sessions').iterdir()
        if run('resume_bash', '--resume', session.name, '-p', 'Read value.txt.') != LAST:
            raise ValueError('unexpected second reply')
        exported = run('export', 'sessions', 'export', session.name)
        if len(server.requests) != 3 or not all(b['stream'] for b in server.requests):
            raise ValueError('wrong request count or mode')
        history = server.requests[-1]['input']
        outputs = [item['output'] for item in history if item['type'] == 'function_call_output']
        if len(outputs) != 1 or '42' not in outputs[0] or FIRST not in json.dumps(history):
            raise ValueError('lost history or command output')
        if not all(text in exported for text in (FIRST, 'cat value.txt', LAST)):
            raise ValueError('incomplete export')
        return timings


def summarize(path):
    with path.open() as f:
        rows = list(csv.DictReader(f))
    if len(rows) != TRIALS * 2 * len(CASES):
        raise ValueError('incomplete results')
    for case in CASES:
        for name in ('FreehandR', 'FreeHand'):
            samples = [r for r in rows if r['case'] == case and r['cli'] == name]
            if {int(r['pair']) for r in samples} != set(range(1, TRIALS + 1)):
                raise ValueError('missing pair')
            ms = sorted(float(r['ms']) for r in samples)
            rss = statistics.median(int(r['peak_kib']) for r in samples) / 1024
            print(f'{case:12} {name:10} median {statistics.median(ms):8.2f} ms   '
                  f'p95 {ms[math.ceil(.95 * len(ms)) - 1]:8.2f} ms   median peak RSS {rss:6.2f} MiB')


def main(work):
    binaries = [('FreehandR', work / 'freehandr'), ('FreeHand', work / 'venv/bin/freehand')]
    cpu = next(line.split(':', 1)[1].strip() for line in Path('/proc/cpuinfo').read_text().splitlines()
               if line.startswith('model name'))
    meta = dict(cpu=cpu, logical_cpus=len(os.sched_getaffinity(0)), kernel=platform.release(),
                python=platform.python_version(), glibc=platform.libc_ver()[1], trials=TRIALS, warmups=WARMUPS)
    print(meta)
    Path('results/environment.json').write_text(json.dumps(meta, indent=2) + '\n')
    path = Path('results/samples.csv')
    with HTTPServer(('127.0.0.1', 0), Responses) as server, path.open('w') as f:
        threading.Thread(target=server.serve_forever, daemon=True).start()
        writer = csv.writer(f, lineterminator='\n')
        writer.writerow(('pair', 'order', 'cli', 'case', 'ms', 'peak_kib'))
        for i in range(-WARMUPS, TRIALS):
            for position, (name, binary) in enumerate(binaries[::1 if i % 2 == 0 else -1], 1):
                timings = trial(server, work, name, binary)
                if i >= 0:
                    for case in CASES:
                        writer.writerow((i + 1, position, name, case, *timings[case]))
            if (i + 1) % 10 == 0:
                print(f'{i + 1} timed pairs complete')
        server.shutdown()
    summarize(path)


if __name__ == '__main__':
    if sys.argv[1] == '--summary':
        summarize(Path(sys.argv[2]))
    else:
        main(Path(sys.argv[1]).resolve())
