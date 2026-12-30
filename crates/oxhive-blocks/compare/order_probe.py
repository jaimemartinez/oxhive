"""The order in which the original prints the options of blkdebug."""
import subprocess, json, re, itertools
subprocess.run("qemu-img create -q -f raw r 1M",shell=True)
one={"config":"/dev/null","align":512,"max-transfer":512,"opt-write-zero":512,"max-write-zero":512,"opt-discard":512,"max-discard":512}
inj={"event":"read_aio","errno":5,"state":1,"iotype":"read","sector":7,"once":False,"immediately":False,"delay-ns":0}
sett={"event":"l2_update","state":1,"new_state":2}
for back in (False,True):
    keys=dict(one)
    for n in range(3):
        for k,v in inj.items(): keys[f"inject-error.{n}.{k}"]=v
        for k,v in sett.items(): keys[f"set-state.{n}.{k}"]=v
    items=list(keys.items())
    if back: items.reverse()
    d={"driver":"blkdebug","image":{"driver":"file","filename":"r"}}
    d.update(items)
    p=subprocess.run(["qemu-img","info","-f","blkdebug","json:"+json.dumps({k:v for k,v in d.items() if k!="driver"})],capture_output=True,text=True)
    m=re.search(r"^image: json:(.*)",p.stdout,re.M)
    print("PROBE",list(json.loads(m[1])) if m else p.stderr[:300])
