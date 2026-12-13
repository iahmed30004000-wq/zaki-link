#!/usr/bin/env python3
"""Fails when any PowerShell in the repository does not parse: every tracked *.ps1, and the `run:` of every workflow step that GitHub
runs with PowerShell (an explicit `shell: pwsh|powershell`, or no shell at all on a windows runner). The parsing itself is done by
PowerShell's own parser (Parse-PowerShell.ps1), so this catches what only shows up when a step runs.

  python3 desklink/tools/check-powershell.py [--pwsh PATH] [FILES...]   (no FILES: everything tracked by git)
"""
import os, re, subprocess, sys, tempfile
import yaml

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = subprocess.check_output(['git', 'rev-parse', '--show-toplevel'], cwd=HERE, text=True).strip()
PS_SHELLS = ('pwsh', 'powershell')


def shell_of(step, job, wf):
    s = step.get('shell') or ((job.get('defaults') or {}).get('run') or {}).get('shell') or ((wf.get('defaults') or {}).get('run') or {}).get('shell')
    if s:
        return str(s).split()[0]
    return 'pwsh' if 'windows' in str(job.get('runs-on', '')).lower() else 'bash'


def workflow_steps(path):
    wf = yaml.safe_load(open(path, encoding='utf-8'))
    for jid, job in (wf.get('jobs') or {}).items():
        for i, step in enumerate(job.get('steps') or []):
            run = step.get('run')
            if run and shell_of(step, job, wf) in PS_SHELLS:
                yield f'{os.path.relpath(path, ROOT)}#{jid}/{step.get("name") or i}', run


def main(argv):
    pwsh = 'pwsh'
    if '--pwsh' in argv:
        i = argv.index('--pwsh'); pwsh = argv[i + 1]; del argv[i:i + 2]
    files = argv or subprocess.check_output(['git', 'ls-files', '-z'], cwd=ROOT, text=True).split('\0')
    parse = []
    tmp = tempfile.mkdtemp(prefix='zl-ps-')
    label = {}
    n = 0
    for f in files:
        if not f:
            continue
        p = f if os.path.isabs(f) else os.path.join(ROOT, f)
        if f.endswith('.ps1'):
            parse.append(p); label[p] = os.path.relpath(p, ROOT)
        elif re.search(r'(^|/)\.github/workflows/[^/]+\.ya?ml$', f.replace('\\', '/')):
            for name, run in workflow_steps(p):
                n += 1
                out = os.path.join(tmp, f'step{n}.ps1')
                # ${{ ... }} is filled in by GitHub before PowerShell sees the text: a plain word stands in for it
                open(out, 'w', encoding='utf-8').write(re.sub(r'\$\{\{.*?\}\}', 'X', run))
                parse.append(out); label[out] = name
    if not parse:
        print('nothing to check'); return 0
    r = subprocess.run([pwsh, '-NoProfile', '-NonInteractive', '-File', os.path.join(HERE, 'Parse-PowerShell.ps1'), *parse], capture_output=True, text=True)
    text = r.stdout + r.stderr
    for k, v in label.items():
        text = text.replace(k, v)
    print(text.strip())
    for line in text.splitlines():
        m = re.match(r'^(.+?):(\d+):(\d+): (.*)$', line)
        if m and os.environ.get('GITHUB_ACTIONS'):
            print(f'::error title=PowerShell parse error::{m.group(1)} line {m.group(2)}: {m.group(4)}')
    print(f'checked {len(parse)} PowerShell script(s) ({n} workflow step(s))')
    return r.returncode


if __name__ == '__main__':
    sys.exit(main(sys.argv[1:]))
