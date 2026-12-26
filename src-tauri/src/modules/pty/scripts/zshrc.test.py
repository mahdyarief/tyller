#!/usr/bin/env python3
"""CI starts the test here; it lives with the scripts in tyller-pty-core."""
import os
import runpy

HERE = os.path.dirname(os.path.abspath(__file__))
TESTS = os.path.join(HERE, "../../../../crates/tyller-pty-core/src/scripts/zshrc.test.py")
runpy.run_path(os.path.normpath(TESTS), run_name="__main__")
