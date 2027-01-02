"""Exercise a single host and a PBX with separate signaling and media hosts."""

import os
import secrets
import subprocess
import sys
import tempfile
import time
from pathlib import Path

PREFIX = Path(os.environ.get("ASTERISK_ROOT", "/")).resolve()
LIB = PREFIX / "usr/lib/x86_64-linux-gnu"


def configure(root: Path, password: str, split: bool) -> None:
    for name in ["db", "run", "spool", "log", "data", "bin", "keys", "cache"]:
        (root / name).mkdir()
    (root / "asterisk.conf").write_text(f"""[directories]
astetcdir => {root}
astmoddir => {LIB}/asterisk/modules
astvarlibdir => {root}/data
astdbdir => {root}/db
astdatadir => {PREFIX}/usr/share/asterisk
astkeydir => {root}/keys
astcachedir => {root}/cache
astagidir => {root}/bin
astspooldir => {root}/spool
astrundir => {root}/run
astlogdir => {root}/log
astsbindir => {root}/bin
[options]
nocolor=yes
nofork=yes
""")
    modules = """res_timing_timerfd res_pjproject res_sorcery_config res_sorcery_memory
    res_sorcery_astdb res_sorcery_memory_cache res_rtp_asterisk res_pjsip
    res_pjsip_authenticator_digest res_pjsip_outbound_authenticator_digest
    res_pjsip_endpoint_identifier_user res_pjsip_registrar res_pjsip_pubsub
    res_pjsip_session res_pjsip_sdp_rtp chan_pjsip res_pjsip_refer pbx_config
    bridge_simple app_echo app_dial codec_g722 codec_alaw codec_ulaw codec_a_mu""".split()
    (root / "modules.conf").write_text(
        "[modules]\nautoload=no\n" + "".join(f"load={m}.so\n" for m in modules)
    )
    (root / "extensions.conf").write_text("""[lab]
exten => 600,1,Answer()
same => n,Echo()
same => n,Hangup()
exten => 602,1,Dial(PJSIP/desk,5)
same => n,Hangup()
exten => 603,1,Dial(PJSIP/other,5)
same => n,Hangup()
""")
    (root / "logger.conf").write_text("[logfiles]\nconsole => notice,warning,error,verbose\n")
    (root / "rtp.conf").write_text(
        "[general]\nrtpstart=30000\nrtpend=31999\nicesupport=no\nstrictrtp=no\n"
    )
    for f in [
        "pjproject",
        "sorcery",
        "features",
        "cdr",
        "cel",
        "acl",
        "manager",
        "indications",
        "udptl",
        "codecs",
        "stasis",
        "ari",
        "http",
        "extconfig",
        "dnsmgr",
    ]:
        (root / (f + ".conf")).write_text(
            "[general]\n" if f not in ("sorcery", "acl", "extconfig", "stasis") else ""
        )
    (root / "pjsip.conf").write_text(
        f"""[global]
type=global
default_realm=roomkit
[udp]
type=transport
protocol=udp
bind=127.0.0.{2 if split else 1}:25066
"""
        + "".join(
            f"""
[{user}]
type=endpoint
context=lab
disallow=all
allow=ulaw,alaw,g722
auth={user}-auth
aors={user}
direct_media=no
media_address=127.0.0.{3 if split else 1}
bind_rtp_to_media_address=yes
rtp_symmetric=no
ice_support=no
[{user}-auth]
type=auth
auth_type=userpass
username={user}
password={password}
[{user}]
type=aor
max_contacts=1
remove_existing=yes
"""
            for user in ("caller", "desk", "other")
        )
    )


def wait_ready(root: Path, pbx: subprocess.Popen[bytes]) -> None:
    for _ in range(100):
        if pbx.poll() is not None:
            raise RuntimeError("Asterisk exited during startup")
        if "Asterisk Ready" in (root / "output").read_text(errors="replace"):
            return
        time.sleep(0.05)
    raise TimeoutError("Asterisk did not start")


def run_tests(root: Path, client: list[str], split: bool) -> None:
    password = secrets.token_hex(24)
    configure(root, password, split)
    command = [str(PREFIX / "usr/sbin/asterisk"), "-C", str(root / "asterisk.conf")]
    env = dict(os.environ, LD_LIBRARY_PATH=str(LIB))
    with (
        (root / "output").open("w") as log,
        subprocess.Popen(
            [*command, "-f", "-n", "-vvv"],
            stderr=subprocess.STDOUT,
            stdout=log,
            env=env,
            stdin=subprocess.DEVNULL,
        ) as pbx,
    ):
        try:
            wait_ready(root, pbx)
            subprocess.run(
                client,
                env=dict(
                    os.environ,
                    ROOMKIT_TEST_PBX_PASSWORD=password,
                    ROOMKIT_TEST_SPLIT_PBX=str(int(split)),
                ),
                timeout=30,
                check=True,
            )
        finally:
            pbx.terminate()
            try:
                pbx.wait(3)
            except subprocess.TimeoutExpired:
                pbx.kill()
    output = (root / "output").read_text(errors="replace")
    if "Removed contact 'sip:desk@127.0.0.1:" not in output:
        raise RuntimeError("Asterisk did not confirm unregistration of the desk")


if __name__ == "__main__":
    if os.environ.get("ROOMKIT_PROVIDERS_NO_NETWORK") != "1":
        sys.exit("Use scripts/no-network.sh to isolate the PBX")
    if len(sys.argv) != 2:
        sys.exit("Pass the compiled sip_pbx test binary or --python")
    if sys.argv[1] == "--python":
        client = [sys.executable, "-I", str(Path(__file__).with_name("asterisk_phone.py"))]
    else:
        client = [str(Path(sys.argv[1]).resolve(strict=True)), "--ignored", "--test-threads=1"]
    for split in (False, True):
        with tempfile.TemporaryDirectory() as folder:
            print("PBX with separate RTP relay" if split else "Single host PBX", flush=True)
            run_tests(Path(folder), client, split)
