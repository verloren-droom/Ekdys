"""Build a macOS drag-to-Applications disk image from an existing app."""
from pathlib import Path
import subprocess
import tempfile


def build_macos_disk_image(bundle, image):
    with tempfile.TemporaryDirectory() as temporary:
        contents = Path(temporary)
        subprocess.run(['ditto', bundle, contents / 'Ekdys.app'], check=True, timeout=120)
        (contents / 'Applications').symlink_to('/Applications', target_is_directory=True)
        subprocess.run(['hdiutil', 'create', '-quiet', '-volname', 'Ekdys', '-fs', 'HFS+', '-format', 'UDZO',
                        '-srcfolder', contents, image], check=True, timeout=300)
    subprocess.run(['hdiutil', 'verify', '-quiet', image], check=True, timeout=120)
