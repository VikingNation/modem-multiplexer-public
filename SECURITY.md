# Security

## Reporting a problem

Please **don't open a public issue** for a security problem. Report it privately through GitHub:
**Security → Report a vulnerability** on this repository
(https://github.com/VikingNation/modem-multiplexer-public/security/advisories/new).

Include what you found, how to reproduce it, the version and commit (shown at the bottom of every
page), and what someone could do with it. You'll get a reply when it has been looked at. This is a
one-person beta, so that may take a while. Please give time for a fix before telling others.

## Supported versions

Only the latest release is supported. Fixes go into the next release; older ones aren't updated.

## How the program is meant to be run

- **Status and configuration pages:** served at `127.0.0.1` (this PC only) by default. The
  configuration page, the setup wizard, starting a modem, restart and shut down only answer
  requests from this PC, whatever address the pages listen on. Requests that change something
  need a header that another web site's page can't send.
- **If you change the web `listen` address** to reach the status page from another computer,
  anyone who can reach that address can see it, change the TX modem and force a disconnect. There
  is no login. Only do it on a network you trust.
- **The ports VarAC and the modems use** (command, data and KISS) have no login either, the same as
  VARA's own ports. Keep them on `127.0.0.1` or a trusted network.
- **Traffic logs** (`logs\`) record the callsigns you worked and the text of your messages. Treat
  them as private.
- **Settings files:** the setup wizard and the configuration page change the modems' own settings
  files (`VARA.ini`, `mercury.ini`, Data2G's), and make a dated backup of each first.

## Checking a download

Releases are signed with the author's GnuPG key (K3JSJ@arrl.net), fingerprint
`821A C544 6D1B 881F 285D  2FF6 A651 48C1 5EA5 530E`. Section 2.1 of the
[user guide](docs/06-user-guide.md) explains how to check the zip and `modem-mux.exe`. Only
download releases from this repository's Releases page or from https://k3jsj.net.
