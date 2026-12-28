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

- **Status and configuration pages:** served at `127.0.0.1` (this PC only) until you pair a phone.
  Everything
  that changes something (the TX modem, Force disconnect, starting a modem, restart, shut down,
  the modem catalog), the configuration page and the setup wizard answer only a browser on this
  PC that opened the pages at `127.0.0.1` or `localhost`, whatever address the pages listen on.
  The one exception is a phone you paired (below).
  Requests that change something also need a header that another web site's page can't send. The
  pages refuse requests addressed to a name that isn't theirs, and can't be shown in a frame.
- **Other devices** get only the pairing page until you pair them. They reach it over the home
  network (allowed by default) or Tailscale (off by default), each with a switch on the
  configuration page. The address is open only while a device is paired or a pairing code is live,
  and a switch turned off cuts off its devices at once. Only this PC's own address on each network
  is opened, never an internet address or every address, unless you put that in `[web] listen`.
  "Home network" means whatever private network this PC is on: with a phone paired, also a hotel's
  or a café's Wi-Fi. Turn that switch off on a PC you take there.
  One device may have 16 connections open, all of them 64, and one that gets no answer for 20
  seconds is closed.
- **Paired phones** see the status and events, without file paths, and can change the TX modem and
  Force disconnect, and nothing else. Nothing that
  starts a program, restarts or stops the mux, or touches the configuration, the catalog or the
  list of phones is open to them. Phones are added and removed only on this PC.
  - The one-time code has 8 random characters (40 bits). It is kept only in memory, works once, for
    5 minutes, and ends after 10 wrong tries (5 from one address). In the QR code it is after the
    `#` of the address, which browsers don't send. Opening the link changes nothing; the phone's
    user has to confirm.
  - Each phone then has its own random 256-bit key, in a cookie that scripts and other sites can't
    use. This PC keeps only its SHA-256, in `<configuration>.phones.json`. Codes and keys are never
    logged. Removing a phone works from its next request. 90 days without use ends it too.
  - Phones are accepted only straight from a private address (home network, Tailscale or another
    VPN), not from an internet address and not with a proxy's headers.
  - **What this doesn't protect:** the pages are plain `http`. Tailscale encrypts the connection
    between the phone and the PC. On an ordinary network address nothing does: someone who can read
    that network's traffic can take the code or the cookie and do what the phone can, until you
    remove it. Someone holding the unlocked phone can too. Browsers send a cookie to every port of
    the same address, so another web server on this PC, at that address, would receive it.
- **Never open the port to the internet:** no router port forwarding, tunnel or Tailscale Funnel.
- **Never tunnel or forward the local port** (`127.0.0.1:8088`): no SSH port forwarding, reverse
  proxy, tunnel service or router port forwarding to it. A visitor who comes through one looks
  like someone on this PC, who may change everything, including which programs the mux starts.
  Requests with a proxy's usual headers (`Forwarded`, `X-Forwarded-*`, `Via`,
  `Tailscale-User-*`) get only the pairing page, but not every proxy or tunnel sends them.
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
