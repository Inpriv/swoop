"""Each test starts with fresh settings. This carries GNOME's permission from one to
the next, so its window has to be answered only once (see gnome_allow.sh)."""
import os, shutil
KEEP = os.environ.get("XDG_RUNTIME_DIR", "") + "/state/swoop/gnome-permission"
ON = os.environ.get("XDG_CURRENT_DESKTOP") == "GNOME"
def lend(d):
    if ON: os.makedirs(d + "/swoop", exist_ok=True); shutil.copy(KEEP, d + "/swoop/gnome-permission")
def take_back(d):
    if ON and os.path.exists(d + "/swoop/gnome-permission"): shutil.copy(d + "/swoop/gnome-permission", KEEP)
