# Local experiments

Use an experiment to settle a decision with a small, repeatable check. Record
what would change your mind before you run it. The built-in
[numerical backend](NUMERICAL.md) supports bounded sweeps, simulations and
threshold searches without Docker. Choose the container backend for an
existing script, a project test or a simulation that needs its own runtime.

## Enable a local workspace

Experiments start disabled. Container jobs require both `settings.enabled`
and `settings.container.enabled`, a local project directory and 1–32
approved images. Only enable them for a project and image you trust. Review
the image contents for baked-in credentials. The experiment can read anything
in the selected image or in the files you approve.

Use a local Docker engine running Linux containers. The runner looks for
Docker Desktop at `C:\Program Files\Docker\Docker\resources\bin\docker.exe`
on Windows. It checks `/usr/bin/docker`, `/usr/local/bin/docker`,
`/opt/homebrew/bin/docker` and the Docker Desktop app on Unix. By default it
uses the [local Docker socket or named pipe](https://docs.docker.com/reference/cli/docker/#specify-daemon-host--h---host).
The current context, Docker environment variables and user client
configuration have no effect. Remote endpoints are unsupported.

On Unix, select another trusted local engine by setting
`PROSPECTOR_DOCKER_SOCKET` in the environment that starts Prospector. Use
an absolute filesystem path. For example, choose the line matching your
installation.

```sh
# Rootless Docker on Linux
export PROSPECTOR_DOCKER_SOCKET="${XDG_RUNTIME_DIR:?}/docker.sock"

# Docker Desktop on macOS
export PROSPECTOR_DOCKER_SOCKET="$HOME/.docker/run/docker.sock"
```

Use the same setting when reopening a decision in another process. Changing
the socket path changes the approval snapshot. The path cannot be supplied
by an experiment proposal. The resolved socket and its parent directories
must belong to you or root. Group- or world-writable directories must have
the sticky bit. An unavailable endpoint blocks execution without falling
back to another engine. `prospector doctor` checks local configuration
without starting Docker. The runtime still has to enforce every resource
limit and isolation requirement, including on rootless installations.

Identify an image you already have on the **same local engine**. For example,
if your local test image is named `my-tests`, use one of these commands.

```powershell
docker.exe --host npipe:////./pipe/docker_engine image inspect --format '{{.Id}}' my-tests
```

```sh
docker --host "unix://${PROSPECTOR_DOCKER_SOCKET:-/var/run/docker.sock}" image inspect --format '{{.Id}}' my-tests
```

Copy the complete `sha256:` ID followed by 64 lowercase hex digits. The image
must have no declared `VOLUME` paths. Prospector never pulls an image and
never runs an experiment executable directly on the host.

Use an existing saved workspace or create one for this check. For example,
in PowerShell run the following command and retain the returned
`workspace_id` and `revision`.

```powershell
'{"operation_id":"parser-workspace-1","decision_id":"parser","text":"Can we keep the parser for archived records?"}' | prospector decision create --json -
```

Feed each JSON document below to the indicated command on standard input.
Substitute your workspace and decision IDs, absolute root and image ID.
Use the latest workspace revision and a fresh operation ID for each change.
Reuse the same request and operation ID only to retry that exact operation.

For `prospector decision settings --json -`, enable review before each run.

```json
{
  "workspace_id": "0123456789abcdef0123456789abcdef",
  "revision": 1,
  "operation_id": "enable-local-tests-1",
  "settings": {
    "enabled": true,
    "require_approval": true,
    "root": "C:\\projects\\parser",
    "container": {
      "enabled": true,
      "allowed_images": ["sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"],
      "cpus": 2,
      "memory_mib": 2048,
      "timeout_secs": 120
    }
  }
}
```

With `require_approval: false`, a valid proposal starts on submission. This
also applies when you enable experiments and omit `require_approval`. Treat
automatic execution as authorization to run proposed code with every listed
image and read eligible files from that root. Choose a dedicated project
directory with no private material. To disable all experiments, send another
settings update with `"settings": {"enabled": false}`.

## Submit a test and review its result

For `prospector decision experiment --json -`, the following example invokes
an existing shell test in the image. The project supplies the script and
fixture. The image supplies `/bin/sh` and every dependency the test calls.

```json
{
  "workspace_id": "0123456789abcdef0123456789abcdef",
  "revision": 2,
  "operation_id": "check-parser-1",
  "decision_id": "parser",
  "experiment": {
    "purpose": "Does the parser accept the archived sample?",
    "expected_cost": "One local test, at most two minutes",
    "outcomes": [
      {"label": "Sample accepted", "effect": "Keep the existing parser"},
      {"label": "Sample rejected", "effect": "Add a compatibility reader"}
    ],
    "fact_refs": [],
    "input": {
      "backend": "container",
      "spec": {
        "image": "sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
        "argv": ["/bin/sh", "/workspace/tests/check.sh"],
        "files": ["tests/check.sh", "fixtures/sample.txt"]
      }
    }
  }
}
```

Use `fact_refs` for the IDs of live facts the experiment relies on. Supply
2–16 distinct outcomes with at least two different effects on the decision.
A proposal can occupy up to 64 KiB. A workspace holds up to 64 experiments.

In review mode the proposal stays pending. Read the code, arguments, selected
files, cost and possible effects. Supply the returned job ID to
`prospector decision approve --json -`. To cancel a pending or running job,
use `prospector decision cancel --json -` with a fresh operation ID, the
current revision and the same job ID.

```json
{
  "workspace_id": "0123456789abcdef0123456789abcdef",
  "revision": 3,
  "operation_id": "approve-check-parser-1",
  "decision_id": "parser",
  "job_id": "sha256:bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb"
}
```

The snapshot ID covers the image ID, argument vector, ordered filenames and
their exact bytes. Approval also depends on the settings and linked facts.
Changed inputs require a new proposal. Immediately before Docker starts,
Prospector compares the bytes copied into a temporary directory with the
approved snapshot. Only the copied files appear under `/workspace`.

Check the job status, exit code, output and `truncated` flag. A failed engine
check, missing dependency or timeout provides no evidence that the parser
rejected the sample. Treat stdout and stderr as untrusted data. The proposal
and retained output go into local experiment history. Never put credentials
in command arguments, test data or logs.

## Scripts and simulations

For an inline simulation, replace the container `spec` with the following
object. Use an approved local image with Python at the indicated path. The
seed makes the trial sequence repeatable for the chosen image.

```json
{
  "image": "sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
  "argv": ["/usr/local/bin/python3", "-c", "import random; r=random.Random(42); print(sum(r.random() < 0.75 for _ in range(1000)))"],
  "files": []
}
```

For Python project tests, an example argument vector is
`["/usr/local/bin/python3", "-B", "-m", "unittest", "test_parser"]`. Include
`test_parser.py`, `parser.py` and each fixture in `files`. The working
directory is `/workspace`. Tools that write build products must direct them
to `/tmp`. The runner sets `HOME` and `TMPDIR` there and `CARGO_TARGET_DIR`
to `/tmp/target`. Include dependencies in the image in advance.

## What the runner enforces

| Control | Limit |
| --- | --- |
| CPU | 2 CPUs by default, 1–8 configurable |
| Memory | 2 GiB by default, 64–8192 MiB configurable, no additional swap |
| Time | 120 seconds by default, 1–600 configurable, including setup and status checks |
| Process count | 128 |
| Writable space | 128 MiB temporary filesystem at `/tmp` and 16 MiB private shared memory |
| Output | First 32 KiB of each stream, with a truncation flag |
| Command | Absolute Linux executable, at most 128 arguments and 16 KiB total |
| Project inputs | Up to 128 UTF-8 text files, 1 MiB each and 8 MiB combined |

Use exact relative paths with `/` separators, up to 200 bytes each. Names can
contain ASCII letters, digits, spaces, periods, underscores, plus signs and
hyphens. Hidden names, traversal, wildcards, device names, alternate streams,
links, sockets, directories, duplicate names ignoring case and common
credential filenames are refused. Avoid filesystem roots and private
configuration directories such as `.ssh`, `.docker` or `.prospector`.
The runner rejects private key markers and common credential assignments in
files, argument strings and image environment variables. These checks cannot
identify every secret. On Windows, use a local drive.
UNC paths, mapped network drives and reparse points including junctions and
cloud placeholders in the root or input path fail validation.

The [container configuration](https://docs.docker.com/reference/cli/docker/container/create/)
uses UID and GID 65534, a read-only root, all capabilities dropped,
no new privileges, the built-in seccomp filter, no image health checks
and [loopback-only networking](https://docs.docker.com/engine/network/drivers/none/).
The sole [read-only bind mount](https://docs.docker.com/engine/storage/bind-mounts/)
contains the snapshot. No user environment, Docker socket, writable host path
or arbitrary daemon options pass through the proposal. The runner checks
[resource limit support](https://docs.docker.com/engine/containers/resource_constraints/)
and inspects the created container before starting it. Unsupported controls
or Docker creation warnings block execution.

The runner removes its container and temporary snapshot after success,
failure, timeout or cancellation. Cleanup gets a separate eight-second
Docker deadline. If Docker stops responding or Prospector is forcibly
terminated, inspect the local engine for the run-specific
`org.prospector.run` label and check the corresponding temporary directory.
The runner reports a container name when Docker cleanup cannot be confirmed.

## Optional live check

The regular tests simulate Docker responses. To verify a real engine,
explicitly set `PROSPECTOR_TEST_IMAGE_ID` to a trusted full local Linux
image ID with `/bin/sh`, `id`, `ls` and `grep`. The ignored test checks the
effective UID, privileges, network interfaces, scratch and snapshot access,
and a deliberate nonzero exit. Run it only on the machine you intend to test.

```sh
cargo test -p prospector-cli container_runner::tests::live_local_docker_sandbox -- --ignored --exact
```

In Herdr Deck, prefix the command with `deck build run --`.
