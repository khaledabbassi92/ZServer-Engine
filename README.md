# Aegis Quarantine — Rust Multiplayer Zombie Server

A modular, server-authoritative multiplayer zombie survival platform built in **Rust**.

## Platform Overview

```mermaid
flowchart TD
    CLIENT[Game Clients] --> GATEWAY[HTTP / WebSocket / QUIC]
    GATEWAY --> CORE[Server Core]
    CORE --> GAME[Zombie Simulation]
    CORE --> ACCESS[Identity & Permissions]
    CORE --> PROGRESSION[Progression]
    GAME --> DATA[(SQLite / PostgreSQL)]
    ACCESS --> DATA
    PROGRESSION --> DATA
    CORE --> OPS[Operator Console]
    OPS --> ACCESS
    OPS --> GAME
```

## Key Platform Capabilities

| System | What it does |
| --- | --- |
| **Zombie Simulation** | Runs fixed-tick combat, wave events, specialized enemy roles, and adaptive mutations. |
| **Player Progression** | Tracks XP, levels, statistics, rank combinations, and anti-farming limits. |
| **Identity & Access** | Separates player ranks from staff roles and validates permissions at runtime. |
| **Server Security** | Validates combat actions, blocks replayed requests, and protects privileged operations. |
| **Persistence** | Stores accounts, progression, punishments, and audit history in SQLite or PostgreSQL. |
| **Networking** | Provides HTTP, WebSocket, and QUIC interfaces for sessions and multiplayer traffic. |
| **Operations** | Offers an interactive console for moderation, server control, and live inspection. |

## Workspace

```text
crates/
├── zs-core/          Shared types, configuration, validation and rate limits
├── zs-ranks/         Rank inheritance, permissions and privilege isolation
├── zs-progression/   XP, levels, statistics and player profiles
├── zs-persistence/   SQLite/PostgreSQL storage, authentication and audit logs
├── zs-zombie/        Simulation, combat, waves and adaptive enemy AI
├── zs-commands/      Typed commands, moderation and confirmations
├── zs-network/       QUIC, HTTP/WebSocket gateway and metrics
└── zs-server/        Server binary, operator console and integration tests

config/
├── server.toml
└── content/          Ranks, zombies, waves and weapons
```

## Operator Console

The console groups server operations by purpose:

- **Player inspection:** View online players, profiles, statistics, and activity.
- **Moderation:** Kick, ban, mute, warn, and review punishment history.
- **Progression control:** Manage XP, levels, and progression settings.
- **Gameplay control:** Set difficulty, inspect waves, and manage zombie spawns.
- **Server management:** Inspect shards, reload content, announce updates, and shut down safely.

Privileged actions require the matching permission. Sensitive changes support dry-run or confirmation where applicable, and administrative actions are recorded in audit logs.

## Rank & Authority Model

```mermaid
flowchart TD
    PLAYER[Player Identity] --> PLAYER_RANKS[Player Ranks]
    STAFF[Staff Identity] --> STAFF_ROLES[Staff Roles]
    PLAYER_RANKS --> PLAYER_ACCESS[Player-facing benefits]
    STAFF_ROLES --> STAFF_ACCESS[Moderation & server permissions]
    PLAYER_ACCESS -. isolated from .- STAFF_ACCESS
```

Player ranks provide identity, progression benefits, and rank combinations. Staff roles grant operational permissions through a separate hierarchy. The privilege firewall prevents player ranks from inheriting moderation, administration, or infrastructure access.

## Network Interfaces

| Interface | Default | Purpose |
| --- | --- | --- |
| HTTP / WebSocket | `0.0.0.0:8090` | Health, metrics, account API, profiles, and multiplayer sessions |
| QUIC | `0.0.0.0:9000` | Multiplayer transport using ALPN `aegis-zs/1` |

Useful endpoints: `GET /health`, `GET /metrics`, `GET /api/v1/servers`, `POST /api/v1/auth/register`, `POST /api/v1/auth/login`, and `GET /ws`.

## Build & Run

Requires Rust 1.80+.

```bash
cargo test --workspace
cargo run -p zs-server
```

Run the isolated gameplay demonstration:

```bash
cargo run -p zs-server -- demo
```
