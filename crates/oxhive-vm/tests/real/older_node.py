#!/usr/bin/env python3
"""Two paired nodes, one of this version and one of an earlier one: real moves with what the second does not know.

older_node.py NEW OLD

NEW and OLD are the programs oxhive-vm of each one. OLD has to be of before the limits of disks. It needs Linux and
/dev/kvm, and no root.
"""
import calendar, http.client, json, os, re, shutil, socket, subprocess, sys, tempfile, time
(NEW, OLD) = map(os.path.abspath, sys.argv[1:3])
DIR = tempfile.mkdtemp(prefix='oxhive-older-node-')
bad = 0

def say(ok, *w):
    global bad
    bad += not ok
    print('ok  ' if ok else 'FAIL', *w, flush=True)

def free():
    with socket.socket() as s:
        s.bind(('127.0.0.1', 0))
        return s.getsockname()[1]

class Node:

    def __init__(s, name, program, port, link):
        (s.name, s.port, s.link, s.cookie) = (name, port, link, None)
        s.data = f'{DIR}/{name}'
        s.program = program
        s.password = None
        s.start()

    def start(s):
        s.log = open(f'{DIR}/{s.name}.log', 'a')
        s.cookie = None
        s.p = subprocess.Popen([s.program, '--data', s.data, 'serve', '--listen', f'127.0.0.1:{s.port}', '--node-listen', f'127.0.0.1:{s.link}'], stdin=subprocess.DEVNULL, stdout=s.log, stderr=subprocess.STDOUT, start_new_session=True)
        for _ in range(150):
            m = re.search('Password: (\\S+)', open(s.log.name).read())
            s.password = m[1] if m else s.password
            if s.password and s.call('POST', '/login', {'user': 'admin', 'password': s.password})[0] == 200:
                return
            time.sleep(0.2)
        sys.exit(open(s.log.name).read())

    def call(s, m, p, b=None):
        c = http.client.HTTPConnection('127.0.0.1', s.port, timeout=60)
        try:
            c.request(m, '/api' + p, None if b is None else json.dumps(b), {'x-oxhive': '1', 'content-type': 'application/json', **({'cookie': s.cookie} if s.cookie else {})})
            r = c.getresponse()
            t = r.read().decode()
        except OSError as e:
            return (0, str(e))
        if r.getheader('set-cookie'):
            s.cookie = r.getheader('set-cookie').split(';')[0]
        return (r.status, json.loads(t) if t[:1] in '{[' and t else t)

    def task(s, m, p, b=None):
        (c, v) = s.call(m, p, b)
        if c != 202:
            return ('refused', v)
        while True:
            t = s.call('GET', f"/tasks/{v['task']}")[1]
            if t['state'] != 'running':
                return (t['state'], t['message'])
            time.sleep(0.1)

    def vm(s, i):
        (c, v) = s.call('GET', f'/vms/{i}')
        return v if c == 200 else None

    def res(s, i):
        v = s.vm(i)
        return v and {k: x for (k, x) in (v['settings'].get('resources') or {}).items() if x is not None and (k, x) != ('importance', 'normal')}

    def gives(s, i):
        return s.vm(i)['settings'].get('give_back')

def kept(n, i):
    """How far from UTC, in hours, a machine keeps its clock, as its node has it written."""
    v = json.load(open(f'{n.data}/vms/{i}/config.json')).get('clock')
    return v and v / 3600

def given(n, i):
    """The one that its QEMU was started with."""
    pid = json.load(open(f'{n.data}/vms/{i}/runtime.json'))['pid']
    a = open(f'/proc/{pid}/cmdline').read().split('\0')
    m = re.match('base=(\\d.*)', a[a.index('-rtc') + 1]) if '-rtc' in a else None
    return m and round((calendar.timegm(time.strptime(m[1], '%Y-%m-%dT%H:%M:%S')) - time.time()) / 3600, 1)

def until(f, limit=90):
    t = time.time()
    while time.time() - t < limit:
        if f():
            return True
        time.sleep(1)
    return False
A = Node('a', NEW, free(), free())
B = None
try:
    make = lambda i, name, **r: A.task('POST', '/vms', {'id': i, 'settings': {'name': name, 'cores': 1, 'memory_mib': 128, 'networks': [], **({'resources': r} if r else {})}, 'disks': [{'size_gib': 1}]})
    print(make(301, 'first'))
    say(A.gives(301) is True, 'alone, a new machine has the device')
    B = Node('b', OLD, free(), free())
    (fa, fb) = (n.call('GET', '/nodes')[1] for n in (A, B))
    (pa, pb) = (fa['fingerprint'], fb['fingerprint'])
    print(A.call('POST', '/nodes', {'name': 'b', 'fingerprint': pb, 'address': f'127.0.0.1:{B.link}'}), B.call('POST', '/nodes', {'name': 'a', 'fingerprint': pa, 'address': f'127.0.0.1:{A.link}'}))
    say(A.call('GET', '/node')[1]['memory_returns_not_in'] == ['b'], 'with an older one paired, it is said which')
    time.sleep(8)
    say(A.call('GET', '/node')[1]['memory_returns_not_in'] == ['b'], 'also after they have spoken')
    later = {'disk_limit': 200, 'network_limit': 50}
    print(make(302, 'second', cpu_limit=150, **later))
    say(not A.gives(302), 'now a new machine is made without it')
    for i in (301, 302):
        print(A.task('POST', f'/vms/{i}/power/start'))
    to = lambda n: {'node': n, 'disks': 'copy'}
    c = A.call('POST', '/vms/301/migrate/check', to(pb))[1]
    say(any(('switch the machine off' in r for r in c['reasons'])), 'one that runs with it cannot go', c['reasons'])
    c = A.call('POST', '/vms/302/migrate/check', to(pb))[1]
    say(c['reasons'] == [] and 'nor guarantees' in (c['loses'] or ''), 'the other one can, and it is said what it loses', c['reasons'], c['loses'])
    r = A.task('POST', '/vms/302/migrate', to(pb))
    say(r[0] != 'ok' and 'accepted' in str(r[1]), 'not without accepting it', r)
    r = A.task('POST', '/vms/302/migrate', {**to(pb), 'lose': True})
    say(r[0] == 'ok', 'moved while it runs', r)
    say(until(lambda : B.vm(302) and B.vm(302)['status'] == 'running', 20) and A.vm(302) is None, 'it runs there')
    say(B.res(302) == {'cpu_limit': 150}, 'with what that version knows', B.res(302))
    r = B.task('POST', '/vms/302/migrate', to(pa))
    say(r[0] == 'ok' and A.vm(302)['status'] == 'running', 'and back, while it runs', r)
    say(A.res(302) == {'cpu_limit': 150, **later}, 'with everything again', A.res(302))
    nested = A.call('GET', '/vms/302')[1]['settings'].get('nested')
    say(nested is False, 'and still without others inside it', nested)
    # A Windows that keeps its clock in the zone of the Pacific.
    print(make(304, 'clock'))
    A.p.terminate()
    A.p.wait(30)
    config = f'{A.data}/vms/304/config.json'
    v = json.load(open(config))
    v['settings']['system'], v['clock'] = 'windows', -8 * 3600
    json.dump(v, open(config, 'w'))
    A.start()
    r = A.task('POST', '/vms/304/power/start')
    say(r[0] == 'ok' and given(A, 304) == -8, 'a Windows starts with its clock as it left it', r, given(A, 304))
    r = A.task('POST', '/vms/304/migrate', {**to(pb), 'lose': True})
    say(r[0] == 'ok' and B.vm(304)['status'] == 'running', 'it moves to the older one while it runs', r)
    r = B.task('POST', '/vms/304/migrate', to(pa))
    say(r[0] == 'ok' and A.vm(304)['status'] == 'running', 'and back', r)
    say(until(lambda: kept(A, 304) == -8), 'where its clock is learned again', kept(A, 304))
    A.task('POST', '/vms/304/power/stop')
    r = A.task('POST', '/vms/304/migrate', {**to(pb), 'lose': True})
    say(r[0] == 'ok', 'it moves there switched off', r)
    r = (B.task('POST', '/vms/304/power/start'), B.task('POST', '/vms/304/power/stop'), B.task('POST', '/vms/304/migrate', to(pa)))
    say(all(x[0] == 'ok' for x in r), 'starts there, and comes back switched off', r)
    A.p.terminate()
    A.p.wait(30)
    v = json.load(open(config))
    v['clock'] = -8 * 3600
    json.dump(v, open(config, 'w'))
    A.start()
    A.task('POST', '/vms/301/power/stop')
    r = A.task('POST', '/vms/301/migrate', {**to(pb), 'lose': True})
    say(r[0] == 'ok', 'switched off, the first one goes too', r)
    r = B.task('POST', '/vms/301/power/start')
    say(r[0] == 'ok', 'and starts there', r)
    c = B.task('POST', '/vms/301/migrate', to(pa))
    say(c[0] == 'ok' and A.gives(301) is True, 'and comes back while it runs, with its choice', c, A.gives(301))
    q = A.call('GET', '/vms/301')[1]
    say(q['status'] == 'running' and (q.get('shape') or {}).get('gives') in (None, False), 'without the device until it is switched off', q.get('shape'))
    B.p.terminate()
    B.p.wait(30)
    B.program = NEW
    B.start()
    say(until(lambda : A.call('GET', '/node')[1]['memory_returns_not_in'] == [], 90), 'once the other one is updated, nothing is in the way')
    print(make(303, 'third'))
    say(A.gives(303) is True, 'and new machines have it')
    A.task('POST', '/vms/303/power/start')
    r = A.task('POST', '/vms/303/migrate', to(pb))
    say(r[0] == 'ok' and 'without' not in r[1], 'and move while they run', r)
    r = (A.task('POST', '/vms/304/migrate', to(pb)), B.task('POST', '/vms/304/power/start'))
    say(all(x[0] == 'ok' for x in r) and given(B, 304) == -8, 'the clock goes with one that is switched off, and it starts there with it', r, given(B, 304))
finally:
    for n in (A, B):
        if n:
            for i in (301, 302, 303, 304):
                if n.vm(i):
                    n.task('POST', f'/vms/{i}/power/stop')
            n.p.terminate()
            n.p.wait(30)
    shutil.rmtree(DIR, ignore_errors=True)
print(bad, 'failed')
sys.exit(1 if bad else 0)
