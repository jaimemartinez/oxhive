#!/usr/bin/env python3
"""Whether a QEMU mixes the first commands that it is sent, as whoever starts it chose `wait`.

    two-readers.py on|off [TWO-READERS.SO] [TIMES]

It is connected to before it starts, as the launcher of Oxhive does. Ends with 1 if any command went wrong."""

import json, os, socket, subprocess, sys, tempfile

wait, late, times = sys.argv[1], sys.argv[2] if len(sys.argv) > 2 else "", int(sys.argv[3]) if len(sys.argv) > 3 else 10
NAME = "/tmp/a-folder-with-a-long-name-0123456789abcdef/vms/100/disk-0.qcow2"


def once(folder):
    at = f"{folder}/qmp"
    door = socket.socket(socket.AF_UNIX)
    door.bind(at)
    door.listen(1)
    s = socket.socket(socket.AF_UNIX)
    s.settimeout(10)
    s.connect(at)
    env = {**os.environ, **({"LD_PRELOAD": late} if late else {})}
    said = open(f"{folder}/log", "w+")
    p = subprocess.Popen(["qemu-system-x86_64", "-machine", "none", "-nodefaults", "-display", "none", "-chardev", f"socket,id=qmp,fd={door.fileno()},server=on,wait={wait}",
                          "-mon", "chardev=qmp,mode=control"], pass_fds=[door.fileno()], env=env, stdout=said, stderr=said)
    door.close()
    try:
        r = s.makefile("r")
        def ask(cmd, **a):
            s.sendall((json.dumps({"execute": cmd, "id": "x", "arguments": a}) + "\n").encode())
            while True:
                line = r.readline()
                if not line:
                    return "it closed the connection"
                m = json.loads(line)
                if "error" in m:
                    return m["error"]["desc"]
                if "return" in m:
                    return m["return"]
        if (a := ask("qmp_capabilities")) != {}:
            return f"qmp_capabilities: {a}"
        for i in range(20):
            a = ask("blockdev-add", **{"driver": "null-co", "node-name": f"image{i}", "size": 1048576})
            b = ask("blockdev-add", **{"driver": "file", "node-name": "none", "filename": NAME})
            if a != {} or b != f"Could not open '{NAME}': No such file or directory":
                return f"command {i}: {a} / {b}"
    except (OSError, ValueError) as e:
        return repr(e)
    finally:
        p.kill()
        p.wait()


bad = 0
for i in range(times):
    with tempfile.TemporaryDirectory() as f:
        if e := once(f):
            bad += 1
            print(f"{i}: {e}")
print(f"wait={wait}: {bad} of {times} went wrong")
sys.exit(bad > 0)
