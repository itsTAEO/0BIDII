"""What Link remembers between runs: odometer/MPG tracker, oil life, Honda's
oil-life recipe once found, and the last status. Lives in ~/0BIDII/link/."""

from __future__ import annotations

import json
import os
import threading
from pathlib import Path

from .oil_life import OilLife
from .status import Tracker


def link_dir() -> Path:
    from ..session import DATA_DIR

    return DATA_DIR / "link"


class LinkStore:
    def __init__(self, folder: Path | None = None):
        self.folder = Path(folder) if folder else link_dir()
        self.path = self.folder / "state.json"
        self.lock = threading.RLock()
        d = self._load()
        self.tracker = Tracker.from_dict(d.get("tracker"))
        self.oil = OilLife.from_dict(d.get("oil"))
        self.recipe: dict | None = d.get("honda_oil_recipe")
        self.last_status: dict | None = d.get("last_status")
        self.settings: dict = d.get("settings") or {}

    def _load(self) -> dict:
        try:
            return json.loads(self.path.read_text())
        except (OSError, ValueError):
            return {}

    def save(self) -> None:
        with self.lock:
            data = {
                "tracker": self.tracker.to_dict(),
                "oil": self.oil.to_dict(),
                "honda_oil_recipe": self.recipe,
                "last_status": self.last_status,
                "settings": self.settings,
            }
            try:
                self.folder.mkdir(parents=True, exist_ok=True)
                tmp = self.path.with_suffix(".tmp")
                tmp.write_text(json.dumps(data, indent=1))
                os.replace(tmp, self.path)
            except OSError:
                pass

    @property
    def hunt_dir(self) -> Path:
        return self.folder / "hunt"
