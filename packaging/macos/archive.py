"""Prepare an already signed release for Xcode's Developer ID upload."""
import argparse
import datetime
from pathlib import Path
import plistlib
import subprocess


def archive(app: Path, output: Path) -> None:
    info = plistlib.loads((app / "Contents/Info.plist").read_bytes())
    if app.name != "Graffitty.app" or info["CFBundleIdentifier"] != "com.graffitty.app":
        raise ValueError("Expected the Graffitty release app")
    if output.suffix != ".xcarchive" or output.exists():
        raise ValueError("Supply a new .xcarchive path")
    subprocess.run(["codesign", "--verify", "--deep", "--strict", app], check=True)
    signature = subprocess.run(
        ["codesign", "-dvv", app], capture_output=True, text=True, check=True
    ).stderr.splitlines()
    identity = next(line.removeprefix("Authority=") for line in signature
                    if line.startswith("Authority=Developer ID Application:"))
    team = next(line.removeprefix("TeamIdentifier=") for line in signature
                if line.startswith("TeamIdentifier="))
    props = {key: info[key] for key in (
        "CFBundleIdentifier", "CFBundleVersion", "CFBundleShortVersionString"
    )}
    props.update(ApplicationPath="Applications/Graffitty.app",
                 Architectures=subprocess.check_output(
                     ["lipo", "-archs", app / "Contents/MacOS/Graffitty"], text=True
                 ).split(), SigningIdentity=identity, Team=team)
    options = output.with_suffix(".export.plist")
    with options.open("xb") as f:
        plistlib.dump(dict(method="developer-id", destination="upload", teamID=team,
                           signingStyle="manual", signingCertificate="Developer ID Application"), f)
    destination = output / "Products" / props["ApplicationPath"]
    destination.parent.mkdir(parents=True)
    subprocess.run(["ditto", app, destination], check=True)
    with (output / "Info.plist").open("xb") as f:
        plistlib.dump(dict(ApplicationProperties=props, ArchiveVersion=2,
                           CreationDate=datetime.datetime.now(datetime.timezone.utc).replace(tzinfo=None),
                           Name="Graffitty", SchemeName="Graffitty"), f)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("app", type=Path)
    parser.add_argument("output", type=Path)
    args = parser.parse_args()
    archive(args.app.resolve(), args.output.resolve())
