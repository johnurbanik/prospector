"""Secondary CLI consumer for Prospector workspaces, schema export, and compilation."""

import argparse
import json
from pathlib import Path
import sys

from prospector.compilers import AgentExecutionBundle, compile_agent_bundle, compile_human_report
from prospector.domains import load_domain_packs
from prospector.models import ProspectGraph


def cmd_domains(_args: argparse.Namespace) -> int:
    packs = load_domain_packs()
    print(f"Loaded {len(packs)} Prospector Domain Packs:")
    for pack in packs.values():
        privacy = " [local-only vault default]" if pack.local_only_default else ""
        print(f"  - {pack.id}: {pack.name}{privacy}\n      {pack.summary}")
    return 0


def cmd_export_schemas(args: argparse.Namespace) -> int:
    out_dir = Path(args.out_dir)
    out_dir.mkdir(parents=True, exist_ok=True)
    graph_schema = ProspectGraph.model_json_schema()
    bundle_schema = AgentExecutionBundle.model_json_schema()
    (out_dir / "prospect-graph.schema.json").write_text(
        json.dumps(graph_schema, indent=2) + "\n", encoding="utf-8"
    )
    (out_dir / "agent-bundle.schema.json").write_text(
        json.dumps(bundle_schema, indent=2) + "\n", encoding="utf-8"
    )
    print(f"Exported JSON schemas to {out_dir}")
    return 0


def cmd_compile(args: argparse.Namespace) -> int:
    graph_path = Path(args.workspace)
    graph = ProspectGraph.model_validate_json(graph_path.read_text(encoding="utf-8"))
    if args.target == "human":
        sys.stdout.write(compile_human_report(graph))
    else:
        bundle = compile_agent_bundle(graph)
        sys.stdout.write(bundle.model_dump_json(indent=2) + "\n")
    return 0


def build_parser() -> argparse.ArgumentParser:
    parser = argparse.ArgumentParser(
        prog="prospector",
        description="Prospector secondary CLI: inspect domains, validate graphs, and compile specs.",
    )
    sub = parser.add_subparsers(dest="command", required=True)

    p_dom = sub.add_parser("domains", help="List available starter domain packs.")
    p_dom.set_defaults(func=cmd_domains)

    p_sch = sub.add_parser("export-schemas", help="Export canonical JSON Schemas.")
    p_sch.add_argument("--out-dir", default="schemas", help="Target schema directory.")
    p_sch.set_defaults(func=cmd_export_schemas)

    p_cmp = sub.add_parser("compile", help="Compile a .prospect.json graph to human or agent target.")
    p_cmp.add_argument("workspace", help="Path to .prospect.json file.")
    p_cmp.add_argument("--target", choices=["human", "agent"], default="human")
    p_cmp.set_defaults(func=cmd_compile)

    return parser


def main(argv: list[str] | None = None) -> int:
    parser = build_parser()
    args = parser.parse_args(argv)
    return args.func(args)


if __name__ == "__main__":
    raise SystemExit(main())
