#!/usr/bin/env python3
"""A Windows from its disc, in a machine of the package installed here, as docs/guide/15-windows.md says: Oxhive downloads the disc, the system is
installed on SATA, and then the drivers. After it, packaging/trial/windows.py uses it.

    sudo packaging/trial/windows_new.py --throwaway --licence-accepted --work DIR NAME [PART...]

They are the copies that Microsoft gives for evaluation. Whoever starts this accepts their licence, and says so with --licence-accepted.
What a person would press is pressed here by the keyboard of the page: a key to start from the disc, and the console of the installer (Shift and F10),
where it is told to read the answers. Those, the tools and what is done at the first start are in a small disk that is added for it.

Needs KVM, root, mtools, dosfstools and python3-pil, 60 GiB free and a way to the Internet. Only for a computer that is thrown away after."""
import argparse, os, secrets, subprocess, sys, time, traceback

sys.dont_write_bytecode = True
import cards, installed as t, systems
from agent import Inside
from installed import check, sh, wait
from machines import NAT, Node, title

LINK = "https://go.microsoft.com/fwlink/p/?LinkID={}&clcid=0x409&culture=en-us&country=US"
DRIVERS = "https://fedorapeople.org/groups/virt/virtio-win/direct-downloads/stable-virtio/virtio-win.iso"
SSH = "https://api.github.com/repos/PowerShell/Win32-OpenSSH/releases/latest"
# The number of its link, which of the systems of its disc, the firmware, and whether it wants Secure Boot and a TPM.
KINDS = {
    "windows-11": (2289031, 1, "uefi", True, True),
    "windows-10": (2208844, 1, "bios", False, False),
    "server-2025": (2293312, 2, "uefi", True, True),
    "server-2022": (2195280, 2, "uefi", True, False),
    "server-2019": (2195167, 2, "bios", False, False),
    "server-2016": (2195174, 2, "uefi", False, False),
}
ID, PORT = 9400, 2201

DISKS = {
    "uefi": """<CreatePartitions><CreatePartition wcm:action="add"><Order>1</Order><Type>EFI</Type><Size>260</Size></CreatePartition>
<CreatePartition wcm:action="add"><Order>2</Order><Type>MSR</Type><Size>16</Size></CreatePartition>
<CreatePartition wcm:action="add"><Order>3</Order><Type>Primary</Type><Extend>true</Extend></CreatePartition></CreatePartitions>
<ModifyPartitions><ModifyPartition wcm:action="add"><Order>1</Order><PartitionID>1</PartitionID><Format>FAT32</Format></ModifyPartition>
<ModifyPartition wcm:action="add"><Order>2</Order><PartitionID>3</PartitionID><Format>NTFS</Format></ModifyPartition></ModifyPartitions>""",
    "bios": """<CreatePartitions><CreatePartition wcm:action="add"><Order>1</Order><Type>Primary</Type><Size>500</Size></CreatePartition>
<CreatePartition wcm:action="add"><Order>2</Order><Type>Primary</Type><Extend>true</Extend></CreatePartition></CreatePartitions>
<ModifyPartitions><ModifyPartition wcm:action="add"><Order>1</Order><PartitionID>1</PartitionID><Format>NTFS</Format><Active>true</Active></ModifyPartition>
<ModifyPartition wcm:action="add"><Order>2</Order><PartitionID>2</PartitionID><Format>NTFS</Format></ModifyPartition></ModifyPartitions>""",
}
OF = 'processorArchitecture="amd64" publicKeyToken="31bf3856ad364e35" language="neutral" versionScope="nonSxS"'
ANSWERS = """<?xml version="1.0" encoding="utf-8"?>
<unattend xmlns="urn:schemas-microsoft-com:unattend" xmlns:wcm="http://schemas.microsoft.com/WMIConfig/2002/State">
<settings pass="windowsPE">
<component name="Microsoft-Windows-International-Core-WinPE" OF><SetupUILanguage><UILanguage>en-US</UILanguage></SetupUILanguage>
<InputLocale>en-US</InputLocale><SystemLocale>en-US</SystemLocale><UILanguage>en-US</UILanguage><UserLocale>en-US</UserLocale></component>
<component name="Microsoft-Windows-Setup" OF>
<DiskConfiguration><Disk wcm:action="add"><DiskID>0</DiskID><WillWipeDisk>true</WillWipeDisk>
DISKS</Disk></DiskConfiguration>
<ImageInstall><OSImage><InstallFrom><MetaData wcm:action="add"><Key>/IMAGE/INDEX</Key><Value>INDEX</Value></MetaData></InstallFrom>
<InstallTo><DiskID>0</DiskID><PartitionID>PART</PartitionID></InstallTo></OSImage></ImageInstall>
<UserData><AcceptEula>true</AcceptEula><FullName>trial</FullName><Organization>trial</Organization></UserData></component></settings>
<settings pass="specialize"><component name="Microsoft-Windows-Shell-Setup" OF><ComputerName>TRIAL-WIN</ComputerName><TimeZone>UTC</TimeZone></component>
<component name="Microsoft-Windows-Deployment" OF><RunSynchronous><RunSynchronousCommand wcm:action="add"><Order>1</Order>
<Path>cmd /c for %i in (D E F G H) do if exist %i:\\setup.cmd call %i:\\setup.cmd %i:</Path></RunSynchronousCommand></RunSynchronous></component></settings>
<settings pass="oobeSystem"><component name="Microsoft-Windows-International-Core" OF><InputLocale>en-US</InputLocale><SystemLocale>en-US</SystemLocale><UILanguage>en-US</UILanguage><UserLocale>en-US</UserLocale></component>
<component name="Microsoft-Windows-Shell-Setup" OF>
<OOBE><HideEULAPage>true</HideEULAPage><HideOnlineAccountScreens>true</HideOnlineAccountScreens><HideWirelessSetupInOOBE>true</HideWirelessSetupInOOBE><ProtectYourPC>3</ProtectYourPC></OOBE>
<UserAccounts><AdministratorPassword><Value>SECRET</Value><PlainText>true</PlainText></AdministratorPassword>
<LocalAccounts><LocalAccount wcm:action="add"><Name>trial</Name><Group>Administrators</Group><Password><Value>SECRET</Value><PlainText>true</PlainText></Password></LocalAccount></LocalAccounts></UserAccounts>
<AutoLogon><Enabled>true</Enabled><LogonCount>1</LogonCount><Username>trial</Username><Password><Value>SECRET</Value><PlainText>true</PlainText></Password></AutoLogon>
<FirstLogonCommands><SynchronousCommand wcm:action="add"><Order>1</Order><CommandLine>shutdown /s /t 20</CommandLine></SynchronousCommand></FirstLogonCommands>
</component></settings></unattend>
""".replace("OF>", OF + ">")

# In the console of the installer, each way once. What they say is left in the same disk.
# 1: another setup, with the answers. The wizard that is already there stays behind. The one of the discs of 2024 lets no other in (183, it already exists).
# 2: the answers for the previous setup, which that wizard offers and is chosen from outside.
# 3: without any setup, as Microsoft says to put an image by hand. The answers are then for the first start.
GO = """@echo off
if exist X:\\begun%1 exit /b
echo yes >X:\\begun%1
set A=%~d0
md %A%\\said%1
dir /b X:\\ X:\\sources\\*.exe >%A%\\said%1\\files.txt 2>&1
xcopy /e /i /y /q X:\\Windows\\Panther %A%\\said%1\\panther
goto way%1
:way1
set S=X:\\sources\\setup.exe
if not exist %S% set S=X:\\setup.exe
%S% /unattend:%A%\\answers.xml
echo %S% ended with %errorlevel% >%A%\\said1\\ended.txt
exit /b
:way2
reg add HKLM\\SYSTEM\\Setup /v UnattendFile /d %A%\\answers.xml /f >%A%\\said2\\ended.txt 2>&1
copy %A%\\answers.xml X:\\Autounattend.xml
exit /b
:way3
for %%i in (C D E F G) do if exist %%i:\\sources\\install.wim set D=%%i:
(diskpart /s %A%\\apply.txt
dism /Apply-Image /ImageFile:%D%\\sources\\install.wim /Index:NUMBER /ApplyDir:W:\\
W:\\Windows\\System32\\bcdboot W:\\Windows /s S: /f UEFI
md W:\\Windows\\Panther
copy /y %A%\\answers.xml W:\\Windows\\Panther\\unattend.xml) >%A%\\said3\\ended.txt 2>&1
if exist W:\\Windows\\Panther\\unattend.xml wpeutil reboot
"""
APPLY = """select disk 0
clean
convert gpt
create partition efi size=260
format quick fs=fat32
assign letter=S
create partition msr size=16
create partition primary
format quick fs=ntfs
assign letter=W
"""
# Before the first person comes in.
SETUP = """mkdir C:\\trial C:\\Windows\\Setup\\Scripts
copy %1\\* C:\\trial
rem Windows 11 would wait for a network, and its driver comes later.
reg add HKLM\\SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\OOBE /v BypassNRO /t REG_DWORD /d 1 /f
copy %1\\complete.cmd C:\\Windows\\Setup\\Scripts\\SetupComplete.cmd
exit /b 0
"""
COMPLETE = """schtasks /create /f /tn oxtrial /sc onstart /ru SYSTEM /rl highest /tr "powershell -NoProfile -ExecutionPolicy Bypass -File C:\\trial\\drivers.ps1"
powercfg /change standby-timeout-ac 0
powercfg /change monitor-timeout-ac 0
"""
# From the second start on, with the disc of the drivers in: the steps that chapter 15 gives, without anybody to press.
INSTALL = """Start-Transcript C:\\trial\\drivers.log -Append
if (Test-Path C:\\trial\\ready) { exit }
for ($i = 0; $i -lt 120 -and -not $exe; $i++) {
  $exe = Get-Volume | ? DriveType -eq 'CD-ROM' | % { "$($_.DriveLetter):\\virtio-win-guest-tools.exe" } | ? { Test-Path $_ } | Select -First 1
  Start-Sleep 5
}
"drivers: $exe"
$p = Start-Process $exe '/install /quiet /norestart /log C:\\trial\\tools.log' -PassThru -Wait; "ended with $($p.ExitCode)"
$p = Start-Process msiexec '/i C:\\trial\\ssh.msi /qn /norestart' -PassThru -Wait; "ssh ended with $($p.ExitCode)"
net user administrator /active:yes
New-Item -ItemType Directory -Force C:\\ProgramData\\ssh | Out-Null
$keys = 'C:\\ProgramData\\ssh\\administrators_authorized_keys'
Copy-Item C:\\trial\\key.pub $keys
icacls $keys /inheritance:r /grant 'Administrators:F' 'SYSTEM:F'
New-NetFirewallRule -Name trial-ssh -DisplayName 'Trial SSH' -Direction Inbound -Protocol TCP -LocalPort 22 -Action Allow -Profile Any
Set-Service sshd -StartupType Automatic; Restart-Service sshd
Set-Content C:\\trial\\ready yes
Get-Service sshd, QEMU-GA, vdservice -EA SilentlyContinue | Format-Table Name, Status, StartType
"""
# As QEMU calls them. With a + before, those that need Shift.
KEYS = {" ": "spc", "&": "+7", "\\": "backslash", ".": "dot", "%": "+5", "(": "+9", ")": "+0", ":": "+semicolon"}


def press(api, *codes):
    """All of them down and then up, as somebody who holds Shift."""
    events = [{"type": "key", "code": c, "down": True} for c in codes] + [{"type": "key", "code": c, "down": False} for c in reversed(codes)]
    s, v = api.call("POST", f"/vms/{ID}/input", events)
    if s >= 300:
        raise SystemExit(f"it does not take the keys: {s} {v}")
    time.sleep(0.08)


def click(api, x, y):
    """In a screen of 1280 by 800."""
    place = {"type": "move", "x": x * 32767 // 1280, "y": y * 32767 // 800}
    for events in ([place], [{"type": "button", "button": "left", "down": True}], [{"type": "button", "button": "left", "down": False}]):
        api.call("POST", f"/vms/{ID}/input", events)
        time.sleep(0.3)


def write(api, text):
    for c in text:
        k = KEYS.get(c, c.lower())
        press(api, *(["shift", k[1:]] if k[0] == "+" else ["shift", k] if c.isupper() else [k]))
    press(api, "ret")


def answers(work, kind, secret, key):
    """The small disk: one partition that the installer can read."""
    number, index, firmware, *_ = kind
    at = f"{work}/answers"
    os.makedirs(at, exist_ok=True)
    text = ANSWERS.replace("DISKS", DISKS[firmware]).replace("INDEX</Value>", f"{index}</Value>").replace("PART<", f"{3 if firmware == 'uefi' else 2}<").replace("SECRET", secret)
    files = {"answers.xml": text, "go.cmd": GO.replace("NUMBER", str(index)), "apply.txt": APPLY, "setup.cmd": SETUP, "complete.cmd": COMPLETE, "drivers.ps1": INSTALL}
    for name, body in files.items():
        with open(f"{at}/{name}", "w", newline="") as f:
            f.write(body.replace("\n", "\r\n"))
    cards.must("cp", key + ".pub", f"{at}/key.pub")
    import json, urllib.request
    # Whoever does not say who it is shares its turns with everybody that goes out by the same address.
    token = os.environ.get("GH_TOKEN")
    with urllib.request.urlopen(urllib.request.Request(SSH, headers={"authorization": f"Bearer {token}"} if token else {}), timeout=60) as a:
        found = next(x for x in json.load(a)["assets"] if "Win64" in x["name"] and x["name"].endswith(".msi"))
    cards.must("curl", "-fsSL", "--retry", "3", "-o", f"{at}/ssh.msi", found["browser_download_url"])
    raw = f"{work}/answers.raw"
    cards.must("truncate", "-s", "1G", raw)
    subprocess.run(["sfdisk", "-q", raw], input="label: dos\nstart=2048, type=c\n", text=True, check=True)
    cards.must("mkfs.vfat", "-F", "32", "-n", "ANSWERS", "--offset", "2048", raw, str((1 << 20) - 1024))
    cards.must("mcopy", "-i", f"{raw}@@1M", *(f"{at}/{n}" for n in os.listdir(at)), "::/")
    return raw


def fill(raw, work):
    """In place of the empty disk that Oxhive made, with its same owner."""
    disk = f"{cards.MACHINES}/{ID}/disk-1.qcow2"
    cards.must("qemu-img", "convert", "-O", "qcow2", raw, f"{work}/answers.qcow2")
    with open(f"{work}/answers.qcow2", "rb") as a, open(disk, "r+b") as b:
        b.truncate(0)
        while part := a.read(1 << 20):
            b.write(part)


def grown():
    """MiB that its first disk takes up."""
    return os.stat(f"{cards.MACHINES}/{ID}/disk-0.qcow2").st_blocks >> 11


def picture(api, name):
    return systems.picture(api, ID, name)


def install(api, name, work, secret, key):
    number, _, firmware, secure, tpm = KINDS[name]
    title("Oxhive downloads the disc")
    for local, url in ((f"{name}.iso", LINK.format(number)), ("drivers.iso", DRIVERS)):
        s, seen = api.call("POST", "/downloads/look", {"url": url})
        print("   ", s, seen, flush=True)
        s, v = api.call("POST", "/downloads", {"url": url, "name": local, "unchecked": True})
        done = s == 202 and wait(lambda: (lambda x: x if x.get("state") in ("ok", "error") else None)(api.call("GET", f"/tasks/{v['task']}")[1]), 2400)
        if not check(done and done["state"] == "ok", "it is downloaded", local, done or v):
            raise SystemExit("without it there is nothing to try")

    title("the machine")
    settings = {"name": name, "cores": 4, "memory_mib": 6144, "system": "windows", "firmware": firmware, "secure_boot": secure, "tpm": tpm, "screen": {"tools": True}, "iso": f"{name}.iso", "networks": [NAT]}
    api.do("POST", "/vms", {"id": ID, "settings": settings, "disks": [{"size_gib": 40, "bus": "sata"}, {"size_gib": 1, "bus": "sata"}]})
    fill(answers(work, KINDS[name], secret, key), work)
    began = time.monotonic()
    api.turn(ID, "start")
    # "Press any key to boot from CD", for some five seconds, whenever the firmware gets there. One that the wizard does not take for an answer.
    for _ in range(25):
        press(api, "x")
        time.sleep(1)
    picture(api, f"{name}-1-start")
    empty, way = grown(), 1
    # The installer takes its time to come, and only then has it a console.
    for n in range(13):
        time.sleep(35)
        picture(api, f"{name}-2-installer-{n:02}")
        if grown() > empty + 200:
            print(f"    in the way {way} of putting it", flush=True)
            break
        way = 1 if n < 2 else 2 if n < 5 else 3
        press(api, "shift", "f10")
        time.sleep(6)
        write(api, r"(for %i in (C D E F G) do if exist %i:\go.cmd call %i:\go.cmd " + f"{way}) & exit")
        time.sleep(12)
        if n in (2, 3):
            # Next, next, and "Previous Version of Setup".
            for _ in range(2):
                press(api, "alt", "n")
                time.sleep(5)
            picture(api, f"{name}-2-wizard-{n:02}")
            click(api, 397, 601)
            time.sleep(10)
        picture(api, f"{name}-2-told-{n:02}")
    if not check(grown() > empty + 200, "the installer copies Windows to a SATA disk", grown(), "MiB"):
        api.said("POST", f"/vms/{ID}/power/stop")
        cards.must("qemu-img", "convert", "-O", "raw", f"{cards.MACHINES}/{ID}/disk-1.qcow2", f"{work}/said.raw")
        print(sh("mcopy", "-s", "-n", "-i", f"{work}/said.raw@@1M", "::/said*", f"{work}/screens"))
        print(sh("sh", "-c", f"head -c 1500 {work}/screens/said*/ended.txt {work}/screens/said*/files.txt | tail -c 6000; tail -n 40 {work}/screens/said*/panther/setuperr.log"))
        raise SystemExit("the installer does not begin")
    title("installing")
    n = 0
    end = time.monotonic() + 75 * 60
    while api.vm(ID)["status"] != "stopped" and time.monotonic() < end:
        time.sleep(60)
        n += 1
        if n % 3 == 0:
            picture(api, f"{name}-3-installing-{n:02}")
            print(f"    minute {(time.monotonic() - began) / 60:.0f}: {grown()} MiB", flush=True)
    if not check(api.vm(ID)["status"] == "stopped", f"installed, and it switches itself off after its first start, in {(time.monotonic() - began) / 60:.0f} minutes"):
        raise SystemExit("it did not end")

    title("the drivers and the agents")
    api.do("PUT", f"/vms/{ID}/disc", {"iso": "drivers.iso"})
    # What it brought is in C: by now. It would be one more disk for what comes after.
    api.do("POST", f"/vms/{ID}/disks/1/detach", {"sure": False})
    api.do("DELETE", f"/vms/{ID}/detached/1")
    api.turn(ID, "start")
    ssh = Inside(PORT, key)
    ssh.a[-1] = "Administrator@127.0.0.1"
    there = wait(lambda: ssh("hostname")[1].strip().upper() == "TRIAL-WIN", 1500)
    picture(api, f"{name}-4-drivers")
    if not check(there, "with its drivers it has a network, and somebody can log in"):
        raise SystemExit("nobody can log in")
    print(ssh("type C:\\trial\\drivers.log")[1][-2500:])
    check(wait(lambda: (api.vm(ID).get("agent") or {}).get("state") == "up", 300), "its guest agent answers", api.vm(ID).get("agent"))
    check(f" {name.split('-')[1]} " in (api.vm(ID).get("agent") or {}).get("os", ""), "and the page calls it by its name")
    seen = ssh("powershell -NoProfile -Command \"$o=Get-CimInstance Win32_OperatingSystem; $o.Caption + ' ' + $o.Version; 'Secure Boot: ' + $(try{Confirm-SecureBootUEFI}catch{'none'}); "
               "'TPM: ' + $(try{(Get-Tpm).TpmReady}catch{'none'}); Get-PnpDevice -PresentOnly | ? Status -ne 'OK' | % { 'NOT WELL ' + $_.InstanceId + ' ' + $_.FriendlyName }\"", 180)[1]
    print(seen)
    check(("Secure Boot: True" in seen) == secure and ("TPM: True" in seen) == tpm, "Windows sees Secure Boot and the TPM as they were asked for")
    bad = [l for l in seen.splitlines() if "NOT WELL" in l]
    if name == "server-2016":
        # QEMU says with it where processors can be added. This one takes it for buttons, with a driver of its own that does not start, and no disc has another.
        bad = [l for l in bad if "ACPI\\ACPI0010\\" not in l]
    check(not bad, "no device is without a driver", bad)
    api.do("PUT", f"/vms/{ID}/disc", {"iso": None})
    title("off from the page")
    systems.off(api, ID, 600)
    api.turn(ID, "start")
    check(wait(lambda: ssh("hostname")[0] == 0, 900), "and it starts again without any disc")


def main(a):
    os.makedirs(f"{a.work}/screens", exist_ok=True)
    systems.WORK, systems.ID = a.work, ID
    key, secret = f"{a.work}/key", f"Tr-{secrets.token_hex(8)}"
    cards.must("ssh-keygen", "-q", "-t", "ed25519", "-N", "", "-f", key)
    api = Node()
    api.login()
    install(api, a.name, a.work, secret, key)
    here = os.path.dirname(os.path.realpath(__file__))
    for part in a.parts:
        # Each one by itself: what breaks one does not hide the others.
        r = subprocess.run([sys.executable, f"{here}/windows.py", "--vm", str(ID), "--ssh", str(PORT), "--key", key, "--asleep", "60", "--pictures", f"{a.work}/screens", part], env=os.environ | {"PASSWORD": t.password()})
        check(r.returncode == 0, "used:", part)
        picture(api, f"{a.name}-5-{part}")
        if api.vm(ID)["status"] != "running":
            api.said("POST", f"/vms/{ID}/power/start")
        print(sh("df", "-h", "/"))


if __name__ == "__main__":
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("--throwaway", action="store_true", required=True)
    p.add_argument("--licence-accepted", action="store_true", required=True)
    p.add_argument("--work", required=True)
    p.add_argument("name", choices=KINDS)
    p.add_argument("parts", nargs="*", metavar="PART")
    a = p.parse_args()
    if os.geteuid() != 0:
        sys.exit(__doc__)
    try:
        main(a)
    except (SystemExit, LookupError, TypeError, ValueError, OSError, subprocess.SubprocessError) as e:
        traceback.print_exc()
        check(False, type(e).__name__, e)
    if t.failed:
        print(sh("sh", "-c", "grep -v Password: /var/lib/oxhive/logs/vm.log | tail -40; dmesg | tail -15; df -h"))
    print(f"{len(t.failed)} failed", *(" ".join(map(str, f))[:200] for f in t.failed), sep="\n  ")
    sys.exit(bool(t.failed))
