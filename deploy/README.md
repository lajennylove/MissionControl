# Deploying Mission Control

Two supported supervisors. Both rely on the same rule: after the setup wizard writes `.env`,
the binary shuts down gracefully and, when it detects a supervisor, exits with status 0 so the
supervisor starts it again in normal mode (see `crates/mission-control-app/src/restart.rs`).
Started by hand (terminal, `cargo run`), it replaces itself with `exec` instead.

## systemd

`deploy/mission-control.service`. The install steps are in the file's header. The unit must keep
`Restart=always` and `RestartSec=2`: `Restart=on-failure` does not restart a status-0 exit, so
the site would stay stopped after setup. The `User` (`mission-control`) and the install folder
`/opt/mission-control` are placeholders; if you change the folder, change `WorkingDirectory`
and `ReadWritePaths` together. Check it on Linux with `systemd-analyze verify`.

## Docker

`Dockerfile` and `deploy/docker-compose.yml`. Run with `--restart unless-stopped` (or `always`);
`on-failure` does not restart status 0. With no configuration the container starts in setup
mode at `/mc-admin/install`; setup mode is open to the first visitor, so publish the port on
loopback until the wizard is done. `/data` is a volume holding `.env`, the database, uploads
and themes. The image has no health check: Mission Control has no health route yet.

## Override

`MC_RESTART=exec` or `MC_RESTART=exit` forces a restart method when detection is wrong.
