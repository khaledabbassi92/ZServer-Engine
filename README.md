# Aegis Quarantine (MOLDWARD)

An authoritative, modular multiplayer zombie survival server platform written in **Rust**, paired with a web-based operations console (**MOLDWARD**) and dual SQLite / PostgreSQL persistence.

---

## Architecture

![Aegis Quarantine System Architecture](docs/architecture.svg)

All gameplay authority, permission checks, economy updates, and persistence live inside the Rust server (`zs-server`), while the web console communicates over authenticated HTTP endpoints via a lightweight Express proxy. Content rules—ranks, zombies, waves, weapons, items, and sector presets—are loaded directly from `config/content/*.toml`.

---

## Functional & Non-Functional Requirements

### Functional Requirements

| ID | Area | Description |
| :--- | :--- | :--- |
| **FR-01** | Authentication & Sessions | Register/login player accounts, issue signed session tokens, support reconnect grace windows, and expose separate config-backed web admin auth. |
| **FR-02** | Multi-Rank & Privilege System | Support simultaneous, temporary, and server-scoped ranks with DAG inheritance and automatic rank synergies, keeping identity ranks separate from staff roles. |
| **FR-03** | Open-Sector & Wave Loop | Run configurable persistent open-sector quarantine gameplay or wave-based loops with safe zones, bio-fog hazards, supply crates, and shard registration. |
| **FR-04** | Authoritative Combat & AI | Resolve hits, headshots, fire-rate limits, damage, and Adaptive Hive-Mind zombie archetypes/mutations exclusively on the server. |
| **FR-05** | Progression & Anti-Farm | Track XP, levels, kills, headshots, K/D, and waves survived with diminishing returns against farming and idempotent XP ledger entries. |
| **FR-06** | Economy, Stash & Extraction | Persist banked and carried cash, bag/stash inventories, stash capacity upgrades, NPC shop buy/sell, death penalties, and safe-zone extraction. |
| **FR-07** | Trading & Flea Market | Support player-to-player cash/item trade offers and a flea market with active-listing item locks, fees, cancellation, and re-listing support. |
| **FR-08** | Gear, Mods & Durability | Apply combined rank/gear/mod loadout modifiers, degrade equipped gear durability on death, and provide paid repair operations. |
| **FR-09** | Command & Moderation Engine | Execute typed slash commands for inspection, ranks, XP, economy, kicks, temp/perm bans, mutes, warnings, wave control, and hot content reload. |
| **FR-10** | Web Ops Console & Discovery | Provide real-time server overview, player lookup, economy controls, moderation logs, settings, and shard discovery endpoints. |

### Non-Functional Requirements

| ID | Quality Attribute | Target / Implementation |
| :--- | :--- | :--- |
| **NFR-01** | Security & Privilege Isolation | Argon2id password hashing, HMAC-signed tokens, CSRF header checks, and a **Privilege Firewall** ensuring identity ranks can never hold or inherit staff permissions. |
| **NFR-02** | Authoritativeness & Anti-Cheat | Server-side hit validation, per-client rate limiting, and nonce anti-replay protection block duplicated rewards and forged combat intents. |
| **NFR-03** | Transactional Integrity | Atomic database transactions (`BEGIN IMMEDIATE` on SQLite, row locks on PostgreSQL), idempotent ledgers, and escrow checks prevent double-spends and lost items. |
| **NFR-04** | Real-Time Performance | Fixed-rate 20 Hz simulation tick loop with low-overhead QUIC datagrams and WebSocket state updates. |
| **NFR-05** | Reliability & Supervision | Simulation loop failures trigger clean shutdown for supervisor restart; startup validates content packs, repairs legacy economy columns, and supports graceful shutdown. |
| **NFR-06** | Observability & Auditability | Structured `tracing` logs, `/health` status, Prometheus `/metrics`, and persistent audit logs for ranks, commands, punishments, and currency events. |
| **NFR-07** | Modularity & Configurability | Eight decoupled Rust crates and TOML-driven gameplay/sector/economy tuning with hot reload via `/server reload`. |
| **NFR-08** | Portability & Storage Flexibility | Runs standalone out of the box with embedded SQLite (`WAL`), or scales to a shared PostgreSQL backend via `DATABASE_URL`. |

---

## Subsystems

| Subsystem | Role |
| :--- | :--- |
| **`zs-core`** | Shared domain IDs, error types, TOML config/content loaders, admin config, rate limiter, anti-replay nonce guard, and credential validators. |
| **`zs-ranks`** | Evaluates multi-rank DAG inheritance, rank synergies, and runtime permissions while enforcing the Privilege Firewall between identity ranks and staff roles. |
| **`zs-progression`** | Handles XP curves, anti-farm diminishing returns, player stats/cards, currency math, loot rolling, death-loss calculation, and combined rank/gear loadouts. |
| **`zs-persistence`** | Provides the `PlatformStore` abstraction with SQLite and PostgreSQL backends, Argon2id hashing, HMAC tokens, versioned migrations, automatic schema repair, and audit ledgers. |
| **`zs-zombie`** | Runs the fixed-tick simulation loop, open-sector and wave directors, Adaptive Hive-Mind AI and mutations, combat resolution, bio-fog hazards, and supply crate spawning. |
| **`zs-commands`** | Parses and executes typed commands with permission checks, cooldowns, `--dry-run` / `--confirm` safety flags, moderation actions, rank tools, and economy commands. |
| **`zs-network`** | Hosts `GameServerHost`, the Quinn QUIC listener (`:9000`), the Axum REST/WebSocket gateway (`:8090`), session management, shard heartbeats, and Prometheus metrics. |
| **`zs-server`** | Runnable binary that loads config/content, runs startup integrity checks, supervises tasks, attaches the interactive stdin console, and exposes the headless `demo` mode. |
| **Web Ops Console** | React + Vite + Express dashboard (`src/`, `server.ts`) for live overview, players, economy, moderation, logs, console commands, and server settings on port `:3000`. |
| **Config & Content** | Human-editable TOML files under `config/` (`server.toml`, `admin.toml`) and `config/content/` (`ranks`, `zombies`, `waves`, `weapons`, `items`, `sectors`). |

For deeper operational documentation, see [`docs/RANK_AUTHORITY.md`](docs/RANK_AUTHORITY.md) and [`docs/ENGINEERING_REPORT.md`](docs/ENGINEERING_REPORT.md).

---

## Build & Run

### Prerequisites

- **Rust** 1.80+ (`rustup`)
- **Node.js** 22+ and `npm` *(only required for the web ops console)*

### Rust Server Only

```bash
# Run tests
cargo test --workspace

# Start the server (defaults to SQLite at data/aegis_quarantine.db)
cargo run -p zs-server

# Optional: run the headless demo against a temporary database
cargo run -p zs-server -- demo
```

### Server + Web Ops Console

On **Windows**, run the all-in-one launcher:

```bat
start.bat
```

Common flags: `--release`, `--prod`, `--no-browser`, `--skip-install`.

On **Linux / macOS**, start the server and console in two terminals:

```bash
# Terminal 1 — Rust game server
cargo run -p zs-server

# Terminal 2 — Web console
npm install
npm run dev
```

### Default Endpoints & Key Environment Variables

| Endpoint | Default | Purpose |
| :--- | :--- | :--- |
| Web Ops Console | `http://127.0.0.1:3000` | Admin UI & API proxy |
| HTTP / WebSocket API | `http://0.0.0.0:8090` | REST API, `/ws`, `/health`, `/metrics` |
| QUIC Game Listener | `0.0.0.0:9000` | Multiplayer UDP transport (`aegis-zs/1`) |

- `AEGIS_CONFIG` — Path to `server.toml` *(default: `config/server.toml`)*
- `AEGIS_ADMIN_CONFIG` — Path to `admin.toml` *(default: `config/admin.toml`)*
- `DATABASE_URL` — Override DB URL (`sqlite://...` or `postgres://...`)
- `AEGIS_HTTP_BIND` / `AEGIS_QUIC_BIND` — Override listen addresses
- `AEGIS_TOKEN_SECRET` — Session signing secret *(16+ chars; auto-generated if unset)*
