#!/bin/sh
# Entry point inside the Flatpak sandbox.
export PYTHONPATH="/app/lib/0bidii${PYTHONPATH:+:$PYTHONPATH}"
exec python3 -m zerobidii.cli "$@"
