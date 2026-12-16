# /// script
# requires-python = ">=3.12"
# dependencies = ["pyjwt[crypto]"]
# ///
"""Set a TestFlight build's "What to Test" from the changelog.

`whats_new.py BUILD [PLATFORM] [--public]` waits for build BUILD of the
workspace version, on PLATFORM (`IOS`, the default, or `TV_OS`), to finish
processing, then writes `mise run changelog --notes` (repo-tools' shared task)
to the build's en-GB localization: what testers see when they install it.

`--public`, which a release passes, also adds the build to the public
TestFlight group and submits it for beta review, so the public link offers it
once Apple approves. Builds from other pushes stay with internal testers.

Needs the same APPLE_API_* environment as push.py.
"""

import subprocess
import sys
import time
from pathlib import Path

sys.path.insert(0, str(Path(__file__).parent))
from push import call, create, localization, rel, patch, workspace_version  # noqa: E402

BUNDLE_ID = "cc.blit.koan"
LOCALE = "en-GB"
# The external group behind the public TestFlight link.
PUBLIC_GROUP = "Beta"
# Processing usually takes a few minutes; past this the build has a problem
# the upload step already reported.
PATIENCE = 45 * 60
# App Store Connect lists an upload within minutes. A build still unlisted
# past this never arrived: its upload failed.
UNLISTED = 15 * 60


def notes(version=None):
    """The shared changelog task's notes: `version`'s entries, or with none
    what is unreleased since the latest release (that release's own when
    nothing is unreleased). mise's errors go to the log."""
    root = Path(__file__).parents[3]
    command = ["mise", "run", "-q", "changelog", "--notes", *([version] if version else [])]
    return subprocess.run(command, cwd=root, check=True, stdout=subprocess.PIPE, text=True).stdout.strip()


def main():
    public = "--public" in sys.argv
    args = [a for a in sys.argv[1:] if a != "--public"]
    build_number = args[0]
    platform = args[1] if len(args) > 1 else "IOS"
    version = workspace_version()
    # A release's builds show the release, whatever has merged since.
    text = notes(version if public else None)

    app = call("GET", f"/v1/apps?filter[bundleId]={BUNDLE_ID}")["data"][0]
    started = time.time()
    deadline = started + PATIENCE
    while True:
        builds = call(
            "GET",
            f"/v1/builds?filter[app]={app['id']}&filter[version]={build_number}"
            f"&filter[preReleaseVersion.version]={version}"
            f"&filter[preReleaseVersion.platform]={platform}",
        )["data"]
        state = builds[0]["attributes"]["processingState"] if builds else "NOT_YET_LISTED"
        if state == "VALID":
            break
        if state in ("FAILED", "INVALID"):
            sys.exit(f"build {build_number} is {state}")
        if not builds and time.time() > started + UNLISTED:
            sys.exit(f"build {build_number} not listed after {UNLISTED // 60} minutes")
        if time.time() > deadline:
            sys.exit(f"build {build_number} still {state} after {PATIENCE // 60} minutes")
        print(f"build {build_number}: {state}, waiting")
        time.sleep(30)

    build = builds[0]
    existing = call("GET", f"/v1/builds/{build['id']}/betaBuildLocalizations")["data"]
    held = localization(existing, LOCALE)
    if held:
        patch("betaBuildLocalizations", held["id"], {"whatsNew": text})
    else:
        create("betaBuildLocalizations", {"locale": LOCALE, "whatsNew": text}, {"build": rel("builds", build["id"])})
    print(f"What to Test set for {version} ({build_number}): {len(text)} characters")

    if public:
        group = call("GET", f"/v1/betaGroups?filter[app]={app['id']}&filter[name]={PUBLIC_GROUP}")["data"][0]
        # A build that has just turned VALID can still be unknown to the
        # group's relationship, which answers 404. Usually for a minute or so,
        # but v0.79.0's iOS build took more than five, so wait as long as for
        # processing.
        for attempt in range(PATIENCE // 30):
            try:
                call(
                    "POST",
                    f"/v1/betaGroups/{group['id']}/relationships/builds",
                    {"data": [{"type": "builds", "id": build["id"]}]},
                )
                break
            except SystemExit as e:
                if ": 404" not in str(e) or attempt == PATIENCE // 30 - 1:
                    raise
                print(f"build {build_number} not yet addable to {PUBLIC_GROUP}, waiting")
                time.sleep(30)
        if not call("GET", f"/v1/builds/{build['id']}/betaAppReviewSubmission").get("data"):
            try:
                create("betaAppReviewSubmissions", {}, {"build": rel("builds", build["id"])})
            except SystemExit as e:
                # A version's builds go through beta review one at a time; the
                # one in review is what testers get once it is approved.
                if "ANOTHER_BUILD_IN_REVIEW" not in str(e):
                    raise
                print(f"another {version} build is in beta review; {build_number} waits for it")
        print(f"{build_number} added to {PUBLIC_GROUP} and submitted for beta review")


if __name__ == "__main__":
    main()
