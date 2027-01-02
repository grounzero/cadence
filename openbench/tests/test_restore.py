# SPDX-License-Identifier: GPL-3.0-or-later
"""A mocked check of the script that restores an OpenBench backup."""

from __future__ import annotations

import importlib.util
import tempfile
import unittest
from pathlib import Path
from unittest import mock


ROOT = Path(__file__).resolve().parents[1]


def load(name: str, filename: str):
    spec = importlib.util.spec_from_file_location(name, ROOT / filename)
    if spec is None or spec.loader is None:
        raise RuntimeError(f"cannot load {filename}")
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


class RestoreTests(unittest.TestCase):
    def test_restore_owns_the_state_directory_it_writes_into(self) -> None:
        restore = load("cadence_restore_server_owner", "restore-server.py")
        with tempfile.TemporaryDirectory() as temporary_name:
            state = Path(temporary_name) / "state"
            media = state / "media"
            database = state / "db.sqlite3"
            state.mkdir()
            media.mkdir()
            database.write_bytes(b"database")
            child = media / "game.pgn"
            child.write_text("game", encoding="utf-8")

            with mock.patch.object(restore.shutil, "chown") as chown:
                restore.set_restored_owner(
                    state, database, media, "openbench", "openbench"
                )

            owned = [call.args[0] for call in chown.call_args_list]
            self.assertEqual(owned, [state, database, media, child])


if __name__ == "__main__":
    unittest.main()
