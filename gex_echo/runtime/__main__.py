import argparse
import json

from .probe import probe, smoke


def main():
    parser = argparse.ArgumentParser(description="Check your local Codex and Claude Code CLIs.")
    parser.add_argument(
        "--smoke",
        action="store_true",
        help="Send a neutral four-color image request to each configured CLI.",
    )
    if parser.parse_args().smoke:
        from ..routes import ModelRoutes

        report = smoke(ModelRoutes())
    else:
        report = probe()
    print(json.dumps(report))
    return 0 if all(report.values()) else 1


if __name__ == "__main__":
    raise SystemExit(main())
