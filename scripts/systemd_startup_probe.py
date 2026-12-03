"""Bounded, read-only /proc observations of synthetic large-history startups.

No ptrace, signals, extra tools, credentials, environment or command-line reads.
CPU ticks/wait channels/thread names are clues, not Rust user-stack attribution.
"""
import re
import time

INTERVAL = 30
MAX_SAMPLES = 40
MAX_BYTES = 16384
MAX_THREADS = 16


def proc_command(pid):
    assert re.fullmatch(r'[1-9][0-9]*', str(pid)), 'invalid startup PID'
    return f'''(
        printf 'main_pid=%s\\n' {pid}
        for field in stat wchan stack io; do
            printf '\\n/proc/{pid}/%s\\n' "$field"
            head -c 1024 /proc/{pid}/"$field" 2>&1 || :
        done
        count=0
        for task in /proc/{pid}/task/[0-9]*; do
            [ -d "$task" ] || continue
            count=$((count + 1))
            if [ "$count" -gt {MAX_THREADS} ]; then printf '\\nthread_limit_reached\\n'; break; fi
            for field in stat wchan stack; do
                printf '\\n%s/%s\\n' "$task" "$field"
                head -c 1024 "$task/$field" 2>&1 || :
            done
        done
    ) 2>&1 | head -c {MAX_BYTES}'''


class StartupProbe:
    def __init__(self, result, host, stage, checkpoint=None, clock=time.monotonic):
        self.clock, self.host, self.checkpoint = clock, host, checkpoint
        self.started = clock()
        self.next_at = self.started
        self.record = dict(stage=stage, interval_seconds=INTERVAL, max_samples=MAX_SAMPLES,
                           max_bytes_per_sample=MAX_BYTES, max_threads=MAX_THREADS,
                           limitation='Kernel stack only; CPU ticks/wchan/thread names cannot identify a Rust preflight sweep.',
                           samples=[])
        result.setdefault('startup_proc_observations', []).append(self.record)

    def observe(self, properties):
        now = self.clock()
        if now < self.next_at or len(self.record['samples']) >= MAX_SAMPLES:
            return
        pid = properties.get('MainPID', '0')
        if not re.fullmatch(r'[1-9][0-9]*', pid):
            return
        self.next_at = now + INTERVAL
        item = dict(pid=pid, elapsed_seconds=round(now-self.started, 3), properties=dict(properties))
        self.record['samples'].append(item)
        try:
            response = self.host(proc_command(pid), check=False, timeout=3)
            item.update(returncode=response.returncode, stdout=response.stdout[:MAX_BYTES],
                        stderr=response.stderr[:1024], output_at_limit=len(response.stdout) >= MAX_BYTES)
        except Exception as error:
            # Diagnostic failure never becomes a service-health or phase claim.
            item['capture_error'] = type(error).__name__
        item['capture_seconds'] = round(self.clock()-now, 3)
        if self.checkpoint:
            self.checkpoint()
