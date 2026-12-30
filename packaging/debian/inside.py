#!/usr/bin/env python3
"""Runs the steps of a trial inside of the node. Whoever asks is node.py, in the computer outside, by a port that is not of the network: a trial
can take away the network, the firewall and SSH, and its step goes on being heard.

It gets a line of JSON (id, the text of the script, env, cwd, take) and answers with lines: the same id, a letter and the rest. `o`: what it wrote, in base64.
`b`: it is alive. `e`: it ended, with that code."""
import base64, errno, glob, json, os, pwd, select, shutil, signal, subprocess, time

PORT = "/dev/virtio-ports/trial"
# Where what a step leaves is put for the computer outside, which has this folder too.
OUT = "/home/runner/work/_taken"


class Gone(Exception):
    """Nobody is outside: the step was cancelled."""


def send(fd, line):
    data = memoryview(line)
    while data:
        p = select.poll()
        p.register(fd, select.POLLOUT)
        for _, what in p.poll(5000):
            if what & select.POLLHUP:
                raise Gone
        try:
            data = data[os.write(fd, data):]
        except BlockingIOError:
            pass
        except OSError as e:
            if e.errno in (errno.EPIPE, errno.ENODEV):
                raise Gone from None
            raise


def ask(fd):
    line = b""
    while not line.endswith(b"\n"):
        select.select([fd], [], [], 1)
        try:
            more = os.read(fd, 65536)
        except BlockingIOError:
            continue
        if not more:
            # Nobody has come yet, or whoever was there went away in the middle.
            line = b""
            time.sleep(0.1)
        line += more
    return json.loads(line)


def take(patterns):
    for f in (f for p in patterns for f in glob.glob(p)):
        to = OUT + f
        try:
            if os.path.isdir(f):
                shutil.copytree(f, to, dirs_exist_ok=True)
            else:
                os.makedirs(os.path.dirname(to), exist_ok=True)
                shutil.copyfile(f, to)
        except (OSError, shutil.Error) as e:
            yield f"{f} was not taken out: {e}\n"


def run(fd, asked):
    name = asked["id"].encode()
    say = lambda kind, rest=b"": send(fd, name + b" " + kind + b" " + rest + b"\n")
    who = pwd.getpwnam("runner")
    env = {"HOME": who.pw_dir, "USER": "runner", "LOGNAME": "runner", "SHELL": "/bin/bash", "LANG": "C.UTF-8", "DEBIAN_FRONTEND": "noninteractive", "TMPDIR": "/var/tmp", "CHROMEWEBDRIVER": "/usr/bin"} | asked["env"]
    os.makedirs("/run/trial", exist_ok=True)
    script = f"/run/trial/{asked['id']}.sh"
    with open(script, "w") as f:
        f.write(asked["text"])
    r, w = os.pipe()
    # The score is that of whoever tells the end, and not of the step.
    p = subprocess.Popen(["/bin/sh", "-c", f'echo 0 >/proc/self/oom_score_adj; exec setpriv --reuid={who.pw_uid} --regid={who.pw_gid} --init-groups -- /bin/bash -e "$0"', script],
                         stdin=subprocess.DEVNULL, stdout=w, stderr=w, cwd=asked["cwd"], env=env, start_new_session=True)
    os.close(w)
    told = 0
    ended = None
    try:
        while True:
            if select.select([r], [], [], 0.5)[0]:
                got = os.read(r, 48000)
                if not got:
                    break
                say(b"o", base64.b64encode(got))
            elif p.poll() is not None:
                # Something that it left running still has its output: it is not waited for.
                break
            if ended is None and p.poll() is not None:
                ended = time.monotonic()
            if ended and time.monotonic() - ended > 10:
                break
            if time.monotonic() - told > 5:
                say(b"b")
                told = time.monotonic()
        while p.poll() is None:
            say(b"b")
            try:
                p.wait(5)
            except subprocess.TimeoutExpired:
                pass
        for problem in take(asked["take"]):
            say(b"o", base64.b64encode(problem.encode()))
        say(b"e", str(p.returncode if p.returncode >= 0 else 128 - p.returncode).encode())
    except Gone:
        for s in (signal.SIGTERM, signal.SIGKILL):
            try:
                os.killpg(p.pid, s)
            except ProcessLookupError:
                break
            time.sleep(3)
        p.wait()
        list(take(asked["take"]))
    finally:
        os.close(r)


def main():
    while not os.path.exists(PORT):
        time.sleep(0.2)
    fd = os.open(PORT, os.O_RDWR | os.O_NONBLOCK)
    while True:
        asked = ask(fd)
        try:
            # Whatever was left halfway ends here.
            send(fd, b"\n")
            run(fd, asked)
        except Gone:
            pass


if __name__ == "__main__":
    main()
