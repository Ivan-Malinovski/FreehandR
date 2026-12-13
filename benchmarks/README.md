# FreehandR and FreeHand CLI benchmarks

This measures what a user waits for when starting a **new CLI process**. It does not compare how well
models code, how fast they generate tokens, or how the interactive terminal and desktop apps perform.

## Results

Offload ran both release packages on one Google Colab CPU VM on 2026-12-13. The VM reported two logical
CPUs (Intel Xeon at 2.20 GHz), Linux 6.6.159+, glibc 2.39 and CPython 3.13.18. See the
[environment record](environment.json) and [all 240 observations](samples.csv).

| CLI | Command | Median | p95 | Median peak RSS |
| --- | --- | ---: | ---: | ---: |
| FreehandR 0.1.5-r1 | Version | 2.48 ms | 3.50 ms | 5.88 MiB |
| FreeHand 0.1.5 | Version | 130.41 ms | 194.34 ms | 22.12 MiB |
| FreehandR 0.1.5-r1 | New session | 36.73 ms | 55.01 ms | 23.14 MiB |
| FreeHand 0.1.5 | New session | 522.28 ms | 748.32 ms | 45.80 MiB |
| FreehandR 0.1.5-r1 | Resume with Bash | 45.39 ms | 61.66 ms | 12.91 MiB |
| FreeHand 0.1.5 | Resume with Bash | 528.55 ms | 746.36 ms | 43.77 MiB |
| FreehandR 0.1.5-r1 | Markdown export | 3.01 ms | 4.90 ms | 8.00 MiB |
| FreeHand 0.1.5 | Markdown export | 130.86 ms | 192.73 ms | 22.62 MiB |

## Reproduce the run

Use Linux x86-64 with glibc 2.35+, Python 3.13 with `venv`, pip 22.3+ (for `--python`), a C compiler,
Bash, curl, tar and GNU coreutils. From the root of this checkout:

```sh
runner="$PWD/benchmarks/run.sh"
work=$(mktemp -d)
(cd "$work" && bash "$runner")
echo "Results: $work/results"
```

The script downloads the [FreehandR Linux release](https://github.com/Xanawer/FreehandR-releases/releases/tag/v0.1.5-r1)
and [Microsoft FreeHand wheel](https://pypi.org/project/freehand-ai/0.1.5/), checks their SHA-256 hashes and
installs FreeHand in a new virtual environment. It uses [the recorded dependency versions](dependencies.txt)
when present. Downloads and setup are outside the timed region. You can also put the two packages in the
working directory before running the script. No account, API key or model download is needed.

To inspect the [published samples](samples.csv) without installing either CLI, run:

```sh
python3 benchmarks/cli.py --summary benchmarks/samples.csv
```

To regenerate the README charts from the CSV, run `python3 benchmarks/chart.py`. The bars start at zero
and share a scale within each column: 600 ms for time and 50 MiB for peak resident memory.

## Workload

Each trial starts with an empty profile and a project containing one file, `value.txt`, with `42` and a newline.
Both CLIs run the same four commands, each in its own process:

1. `--version` prints the expected release number. This is a minimal command, not time to an interactive prompt.
2. `-p 'Get ready.'` creates a session and receives one scripted reply.
3. `--resume ID -p 'Read value.txt.'` reopens it, runs `cat value.txt` through the real Bash tool and
   receives a second reply. This takes two requests. The driver checks that the final request contains the
   first reply and the command output.
4. `sessions export ID` writes Markdown to stdout. The driver checks both replies and the command in the export.

[The driver](cli.py) runs a loopback HTTP server on the same VM. It streams the same Responses API events
with no added delay, disables title generation and passes only a small, fixed set of environment variables.
The tiny workload makes process startup a large part of each measurement. A real model, larger projects or
longer sessions can change both the absolute times and the relative difference.

## Measurement

Each pair runs both CLIs sequentially, alternating which goes first. Four warm-up pairs precede 30 measured
pairs. OS file caches stay warm; no measured samples are discarded. Shared VM load can still vary.
[The timer](measure.c) starts a monotonic clock just before `fork` and stops it after `wait4` returns.
This includes CLI startup and shutdown but excludes the benchmark driver’s checks. Peak RSS is the Linux
`ru_maxrss` high-water mark, not a sum across processes. The results exclude the mock server and driver.
The summary reports medians and the nearest-rank 95th percentile (29th of 30 sorted times).
