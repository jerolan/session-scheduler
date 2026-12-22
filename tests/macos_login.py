"""Validate the installed LaunchAgent contract without registering it on CI."""
from pathlib import Path
import plistlib
import sys

contents = Path(sys.argv[1])
label = 'com.jerolan.session-scheduler.login'
agent = contents / 'Library' / 'LaunchAgents' / (label + '.plist')
with agent.open('rb') as stream:
    job = plistlib.load(stream)
assert job['Label'] == label
assert job['RunAtLoad'] is True and not job.get('KeepAlive')
assert job['BundleProgram'] == 'Contents/MacOS/scheduler-desktop'
assert job['ProgramArguments'] == ['scheduler-desktop', '--login']
