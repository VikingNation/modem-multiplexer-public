# Modem multiplexer: design part 8, the modem catalog and validation list

Decided 2026-12-18. Requests to support more modems keep coming, so which modems the mux knows
about, and which have been tested with which client programs, moves out of the code and into
two JSON files that K3JSJ publishes and the user can update without a new release.

## The two files

| File | What it holds | Who changes it |
|---|---|---|
| `catalog/modems.json` | Each modem: its name in the configuration page, the mux driver it uses, the program names (`.exe`) and the folders to look in | K3JSJ publishes it; **the user can edit, add and remove modems** on the Modems page |
| `catalog/validation.json` | For each modem and each client program: has it been tested with the mux, and how did it go | **K3JSJ only**: the user can't change it |

Both are built into `modem-mux.exe` (so the mux works with no internet), and published at
`https://downloads.k3jsj.net/modem-multiplexer/modems.json` and `.../validation.json`.

### `modems.json`

```json
{
  "schema": 1,
  "updated": "2026-12-18",
  "default_search": ["%SystemDrive%\\*", "%ProgramFiles%\\*", "%ProgramFiles(x86)%\\*", "%LOCALAPPDATA%\\Programs\\*"],
  "modems": [
    { "id": "vara-hf", "name": "VARA HF", "driver": "vara", "exe": ["VARA.exe"], "search": [] }
  ]
}
```

- **`id`**: short, lowercase, unique (`a-z`, `0-9`, `-`). It joins the two files, and the user's
  edits to the modem. Never reuse or rename one.
- **`name`**: what the configuration page and the wizard show, and what a newly added modem and
  its TX button are called: keep it short.
- **`table_name`** (optional, since beta4): a longer name for the Compatibility table on the
  Modems page only (`ARDOP (to include burst mode)`). Without it the table shows `name`. A mux
  from before beta4 ignores it.
- **`driver`**: how the mux talks to the modem and which fix-ups it gets: `vara`, `mercury`,
  `data2g`, `ardop` (ARDOP_Win or ardopcf, through the translator in `src/ardop.rs`) or
  `generic-vara` (any modem with VARA's TCP command, data and KISS interface, no fix-ups). **A modem can be added from the files alone only if one of these drivers fits.** A
  modem that needs fix-ups of its own needs a new driver, which is code.
- **`exe`**: the program's file names, in order of preference. In each folder searched, the first
  one there is the one found (Mercury: `mercury-ui.exe`, else `mercury.exe`).
- **`search`**: the folders to look in. `%NAME%` is replaced by that environment variable; a path
  ending in `\*` means every folder inside it (one level down), otherwise the folder itself. Empty
  or missing: `default_search`.
- **`homepage`** (optional): where to get the modem.
- **`settings`** (optional): where the modem keeps its own settings, so the configuration page
  can set its ports and callsign to match (below).
- **`shared`** (optional, default false): one copy of the program serves several callsigns, each
  with its own process and settings: a settings file (Data2G, with `--config`; Aether 0.3.0 and
  later, with a radio for each callsign) or arguments (ardopcf, with its port). Scan for modems then
  lets a second callsign add a program another callsign already has.

#### `settings`: the modem's own settings file

Aether's entry, for example:

```json
"settings": { "file": "%APPDATA%\\aether-hf\\station.toml", "format": "toml", "values": [
  { "key": ["callsign"], "value": "{call}" },
  { "key": ["host", "enabled"], "value": true },
  { "key": ["host", "bind"], "value": "127.0.0.1:{cmd}" },
  { "key": ["kiss", "enabled"], "value": true, "when": "kiss" },
  { "key": ["kiss", "bind"], "value": "127.0.0.1:{kiss}" }
] }
```

- **`file`**: `%NAME%` is an environment variable; a relative path is taken from the program's
  folder (VARA's `VARA.ini`, Mercury's `mercury.ini`); `{config}` is the file the modem's
  Arguments name with `--config` (Data2G's settings file for each callsign, which the setup
  wizard makes).
- **`format`**: `toml` or `ini`.
- **`values`**: each `key` is a path: for TOML the tables then the key (`["host", "bind"]`, or
  `["callsign"]` at the top); for INI the section and the key (`["main", "arq_tcp_base_port"]`).
  A `value` is text, a number or true/false. In text, `{call}` is the callsign (the station's
  name), `{cmd}`, `{data}` and `{kiss}` the modem's ports; a value that is only `{cmd}`, `{data}`
  or `{kiss}` is written as a number. With `"when": "kiss"` (or `{kiss}` in it) a value is
  written only if the modem has a KISS port.
- The file must already exist: the modem makes it the first time it runs. Everything else in it
  is kept (spacing, comments, order), and a dated copy (`station.toml.20261219-101500.bak`) is
  made before it is changed.
- The write is refused while one of the entry's `exe` programs is running from the modem's
  folder, since the modem saves its own settings and would undo the change. With `{config}`,
  only a copy started with that file counts (two callsigns share one Data2G install).
- The published entries set the same keys as the setup wizard: VARA HF and VARA FM `[Setup]`
  `TCP Command Port` and `KISS Port`; Mercury `[main]` `arq_tcp_base_port` and
  `broadcast_tcp_port`; Data2G `[General]` `command_port`, `kiss_port` and `mycall`; Aether its
  callsign and host and KISS interfaces.
- A modem in the configuration can name its own file with `settings_file` (the card's
  **Settings file** box): Aether's second radio keeps its settings in
  `%APPDATA%\aether-hf\radios\<id>\station.toml`, not in the catalog's usual file. `%NAME%` is an
  environment variable. When the file is missing or belongs to another station, the page lists
  files of the same name in the folders below the usual one, with the callsign in each, and a
  **Use this** button.
- A file that holds another callsign of the configuration is that station's: the page shows
  it, and the write is refused (409), so N1CALL's card can't change N0CALL's Aether.
- The schema stays 1: an older mux ignores `settings` and `shared`.
- The Modems page shows the file but has no fields for `settings`, `shared` or `table_name`;
  editing a modem there keeps them (`table_name` only while `name` is unchanged). To change
  them, edit `modems.local.json` (or the published file).

### `validation.json`

```json
{
  "schema": 1,
  "updated": "2026-12-18",
  "clients": [ { "id": "varac", "name": "VarAC" } ],
  "results": [
    { "modem": "vara-hf", "client": "varac", "status": "validated",
      "modem_version": "4.9.3", "client_version": "16.1.8", "mux_version": "0.1.0-beta2",
      "date": "2026-12-12", "notes": "" }
  ]
}
```

Clients: VarAC, SafecomLink, Winlink Express (RMS Express), RMS Trimode, BPQ32, QtTermTCP.

| `status` | Shown as | Meaning |
|---|---|---|
| `validated` | Validated | Tested by the author with the mux and this client; works. `notes` may give limits |
| `issues` | Works, with known issues | Works; `notes` says what doesn't |
| `not-working` | Doesn't work | Tested; doesn't work with this client yet |
| `untested` | Not tested | Not tried by the author. **Every pair with no result, and every modem the user added, is this** |

**A result needs a record:** the versions of the modem, the client and the mux, and the date.
`cargo test` checks it. The exceptions are the results validated on the operator's word, with no
versions or date: VARA FM with VarAC (2026-12-26); every modem with SafecomLink, and VARA HF and VARA FM
with Winlink Express (2026-12-27); VARA HF and ARDOP with QtTermTCP (2026-12-29). `cargo test` lists them. Add the details when they are known.

**The list is what the author has tested** (2026-12-29). Others in the community have tested too; their
feedback isn't in it yet, and the Modems page says so. On 2026-12-27 Mercury, Data2G and Aether with
VarAC went from `issues` to `validated`; their notes stay.

## Which copy is used

The mux downloads these two files **only when the user presses Check for updates** on the About
page (from this PC only), never by itself. The one thing it does on the internet by itself is look
for a new version of the mux (`version.asc`, on the same site), shortly after it starts and once a
day; it downloads and installs nothing. `check = false` under `[updates]` turns that off.

Each download of the two files is checked (it must parse, `schema` must be 1, ids valid) before it is saved next to the configuration file
as `modems.downloaded.json` / `validation.downloaded.json`.

For each file, the mux uses the downloaded copy or the built-in one, **whichever has the later
`updated` date** (the downloaded one on a tie). So a new release with a newer list wins over an
old download.

### The user's own changes

Kept in `modems.local.json` next to the configuration file, never in the downloaded or built-in
files, so an update never overwrites them:

```json
{ "schema": 1, "modems": [ { "id": "my-modem", "name": "…", "driver": "generic-vara", "exe": ["x.exe"], "search": ["C:\\X"] } ], "removed": ["vara-fm"] }
```

- A modem in `modems` with the id of a published one **replaces** it (an edited search path or
  program name); with a new id it is **added**.
- `removed` hides published modems.
- **Reset** on the Modems page takes the modem out of `modems.local.json`, so the published entry
  is used again (and unhides it).

## Where it shows

- **Setup wizard:** "Found on this PC" searches with the catalog (`find_programs`). Modems with the
  `vara`, `mercury`, `data2g` and `ardop` drivers fill the wizard's own cards (ARDOP: ARDOP_Win only). (Adding
  `generic-vara` modems from the wizard is a later step: today they are added on the configuration
  page, which sets their ports in the modem when the catalog has `settings` for it.)
- **Configuration page:**
  - **Scan for modems** (a button beside + Add modem on each callsign) lists the catalog's
    programs found on this PC, with their compatibility and whether another callsign uses one.
    **Add** puts a new modem card on the callsign: the catalog name (numbered if taken), its
    driver, the program, host 127.0.0.1 and free ports (`POST /api/config/free-ports`: the
    wizard's scheme, command from 18300 in steps of 100, KISS from 18100, skipping every port
    the page's configuration gives out and any in use on the PC). It doesn't change the modem's
    own settings: the page says which ports to set there, or, for a modem with `settings`, to
    use the button below. Nothing is saved until Save. A program another callsign uses can't be added (each needs its own copy), except
    Data2G, which needs its per-callsign `--config` (the wizard makes it).
  - The **Type** menu lists the catalog's modems by name, then "Other (VARA interface)" and
    "Auto". `mux.toml` still stores only the driver (`type = "vara"`), so the menu shows the
    catalog modem whose program name matches the modem's program (else the first with that
    driver); picking VARA FM for a VARA modem with no program isn't remembered after a reload.
  - A **compatibility line** on each modem card whose program is a catalog modem's. A program
    that isn't (ardopcf with the type ARDOP) gets none.
  - **Set *modem*'s ports and callsign…** on each card whose catalog modem has `settings`
    (`POST /api/config/modem-settings`): it lists what would change in the modem's file (setting,
    now, new) to match the card's ports and the callsign, then **Write these** writes it. It uses
    the ports in the form, saved or not, and says when the modem must be closed first. The
    write is logged on the status page. The label says "ports" alone when the values have no
    `{call}` (VARA, Mercury). A Data2G set up by an older version may have `--command-port` and
    `--kiss-port` in Arguments, which win over the file: once the file has the card's ports, the
    page takes them out of Arguments (then Save), so the file is the one place for the ports,
    as for the other modems. The setup wizard no longer writes them.
- **Modems page** (`/modems`, a link on the status, configuration and About pages): the
  compatibility table (every modem against every client, with versions and notes), the catalog
  with Edit, Add, Remove and Reset, and which copy of each file is in use and its date
  (**Check for updates** is on the About page). The Compatibility section can be closed; the browser remembers it.

## Publishing (K3JSJ)

1. Edit `catalog/modems.json` / `catalog/validation.json` in this repository; bump `updated`.
2. `cargo test` (checks both files).
3. Upload both to `downloads.k3jsj.net/modem-multiplexer/`. **The download Worker must serve
   `.json`** (add it to `ALLOWED_EXTENSIONS` in `cloudflare-bucket-metrics/worker/index.js`). The
   mux asks with the User-Agent `modem-multiplexer/<version>`, which the Worker's bot filter lets
   through; each check counts as a download in the Worker's log.

For testing, `MUX_CATALOG_URL` (ending in `/`) makes Check for updates download from another
address, for example `http://127.0.0.1:8765/` from `python -m http.server`.

## Modems waiting for a driver

Requested, but not in the catalog yet: they don't speak VARA's TCP interface, so none of the
drivers fits, and `generic-vara` would send them commands they don't understand. None at the
moment.

**ARDOP** (noted 2026-12-18) got its own `ardop` driver in beta4 (`src/ardop.rs`): it
translates VarAC's VARA commands to ARDOP's host interface and back, frames the data port, and
sends CQs, beacons and broadcasts in the mux's own format (`src/ardop_fec.rs`). The catalog has one
ARDOP, `ardop-win` (`ARDOP_Win.exe`, with its `ARDOP_Win TNC.ini` for **Set its ports**). In
`validation.json`:

- **With VarAC: validated** (ARDOP_Win 1.9.5.621, 2026-12-26). Only stations running this mux, beta4 or
  later, with ARDOP see its CQs, beacons and broadcasts. With VARA HF beside ARDOP,
  VARA answers again 3 s after each. Not tested yet: weak signals.
- **With Winlink Express: validated** (Winlink Express 1.8.6.13, ARDOP_Win 1.9.5.622, 2026-12-28). It needs beta5
  or later and the modem's `host_port`: Winlink Express uses ARDOP's own interface, in turn with VarAC. Two calls on
  the air. Not tested yet: incoming calls, and VarAC connected at the same time.
- **With SafecomLink: validated** (2026-12-27, on the operator's word).
- **With QtTermTCP: validated** (2026-12-29, on the operator's word).

**ardopcf** isn't in the catalog (decided 2026-12-26), as it hasn't been tested. The `ardop` driver still takes it: on the
configuration page choose the type ARDOP and pick `ardopcf.exe` with **Browse**, with its port in
Arguments. Or add it on the Modems page with the ARDOP driver, and Scan for modems finds it.
An `ardopcf` entry in a user's `modems.local.json` keeps working, as the user's own modem.

**An older mux can't read a catalog with an `ardop` modem:** the driver is unknown to it, so
the whole downloaded file fails its checks and the built-in catalog stays in use (the Modems
page says why). Don't upload this catalog to downloads.k3jsj.net until beta4 is released.

When a driver is built, add the modem to `catalog/modems.json` with that driver, and to the
driver list in `src/config.rs` (`ModemType`).
