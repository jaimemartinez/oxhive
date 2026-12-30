#!/usr/bin/env python3
"""Whether machines with Secure Boot start what is signed only with the certificates of 2023: a new one by itself, and one that has only
those of 2011 when somebody asks for it.

    sudo packaging/trial/secure_boot.py --throwaway --discs FOLDER --pictures FOLDER

The discs are those of secure-discs.sh. Only for a computer that is thrown away after."""
import argparse, os, shutil, sys

sys.dont_write_bytecode = True
import cards, machines, systems
import installed as t
from installed import check, sh, wait
from machines import title

DEBIAN = "/usr/share/OVMF/OVMF_VARS_4M.ms.fd"


def make(api, id, disc, tpm=False, memory=1024):
    settings = {"name": f"secure-{id}", "firmware": "uefi", "secure_boot": True, "tpm": tpm, "cores": 2, "memory_mib": memory, "iso": disc, "networks": []}
    api.do("POST", "/vms", {"id": id, "settings": settings, "disks": [{"size_gib": 1}]})


def ends(api, id, seconds):
    """The disc of Linux switches the machine off when all is well."""
    api.turn(id, "start")
    good = wait(lambda: api.vm(id)["status"] == "stopped", seconds)
    systems.picture(api, id, f"{id}-{'ended' if good else 'stays'}")
    return bool(good)


def main(a):
    os.makedirs(f"{a.pictures}/screens", exist_ok=True)
    systems.WORK = a.pictures
    for disc in ("linux23.iso", "win23.iso"):
        shutil.copy(f"{a.discs}/{disc}", f"/var/lib/oxhive/iso/{disc}")
        sh("chown", "oxhive:", f"/var/lib/oxhive/iso/{disc}")
    api = machines.Node()
    api.login()

    title("a new machine")
    make(api, 301, "linux23.iso")
    check(api.vm(301)["old_keys"] is None, "before its first start nothing is said of its certificates", api.vm(301)["old_keys"])
    check(ends(api, 301, 120), "it starts a Linux signed only with those of 2023")
    check(api.vm(301)["old_keys"] is False, "and it has them", api.vm(301)["old_keys"])

    title("one that has only those of 2011")
    make(api, 302, "linux23.iso")
    path = f"{cards.MACHINES}/302/efi-vars.fd"
    shutil.copy(DEBIAN, path)
    sh("chown", "oxhive:", path)
    check(api.vm(302)["old_keys"] is True, "it is seen that it lacks them", api.vm(302)["old_keys"])
    check(not ends(api, 302, 60), "it does not start that Linux")
    check(api.said("PUT", "/vms/302/security", {"secure_boot": True, "tpm": False, "certificates_2023": True})[0] == "error", "they are not added while it runs")
    api.said("POST", "/vms/302/power/stop")
    wait(lambda: api.vm(302)["status"] == "stopped")
    check(api.vm(302)["old_keys"] is True, "a start changes nothing of it")
    api.do("PUT", "/vms/302/security", {"secure_boot": True, "tpm": False, "certificates_2023": True})
    check(api.vm(302)["old_keys"] is False and os.path.exists(f"{cards.MACHINES}/302/efi-vars.old.fd"), "they are added when it is asked for, and what it had is kept")
    check(ends(api, 302, 120), "and now it starts it")

    title("Windows, with a TPM")
    make(api, 303, "win23.iso", True, 4096)
    api.turn(303, "start")
    # Its installer fills the screen with one colour that is not black, and a window over it.
    seen = wait(lambda: systems.picture(api, 303, "303-windows") > 0.2, 240)
    check(seen, "the installer of Windows 11 signed with those of 2023 comes")
    api.remove(301, 302, 303)


if __name__ == "__main__":
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("--throwaway", action="store_true", required=True)
    p.add_argument("--discs", required=True)
    p.add_argument("--pictures", required=True)
    try:
        main(p.parse_args())
    except (SystemExit, LookupError, TypeError, ValueError, OSError) as e:
        check(False, type(e).__name__, e)
    if t.failed:
        print(sh("sh", "-c", "grep -v Password: /var/lib/oxhive/logs/vm.log | tail -40"))
    print(f"{len(t.failed)} failed")
    sys.exit(bool(t.failed))
