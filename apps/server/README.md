# WingDrive Server

WingDrive with an embedded daemon, HTTP API and web client.

## Overview

`wing-server` runs the WingDrive daemon and exposes RPC endpoints over HTTP. Perfect for:
- **NAS deployments** (TrueNAS, Unraid, Synology, etc.)
- **Headless servers**
- **Remote access** to your WingDrive libraries
- **Docker/container environments**
- **CLI-only usage** with `wing-cli`

## Architecture

```
┌─────────────────────────────────────────┐
│         wing-server (HTTP Server)         │
│  ┌───────────────────────────────────┐  │
│  │  Axum HTTP Server (Port 8080)     │  │
│  │  ├─ /health (healthcheck)         │  │
│  │  └─ /rpc (proxy to daemon)        │  │
│  └───────────────────────────────────┘  │
│               ↓                          │
│  ┌───────────────────────────────────┐  │
│  │  Embedded Daemon                  │  │
│  │  (Unix socket: daemon.sock)       │  │
│  │  ├─ Core VDFS                     │  │
│  │  ├─ Indexing                      │  │
│  │  ├─ P2P Networking                │  │
│  │  └─ File Operations               │  │
│  └───────────────────────────────────┘  │
└─────────────────────────────────────────┘
```

Unlike Tauri (desktop app), the server:
- Embeds the daemon instead of spawning a separate process
- Provides only RPC endpoints (no bundled web UI)
- Proxies RPC requests to daemon via Unix socket
- Provides basic auth for security

## Quick Start

### Development (without Docker)

1. **Build the server:**
   ```bash
   cargo build -p wing-server
   ```

2. **Run the server:**
   ```bash
   # Development mode (creates temp data dir)
   cargo run -p wing-server

   # Production mode (requires DATA_DIR)
   DATA_DIR=/path/to/data cargo run -p wing-server --release
   ```

3. **Access the RPC endpoint:**
   - Health check: http://localhost:8080/health
   - RPC endpoint: http://localhost:8080/rpc
   - Default auth: disabled in dev mode

### Docker Deployment (Recommended)

Perfect for TrueNAS, Unraid, or any Docker-compatible NAS.

1. **Create a `.env` file:**
   ```bash
   # REQUIRED: Set your credentials
   WING_AUTH=admin:your-secure-password

   # Optional: Change port
   PORT=8080

   # Optional: Disable auth (NOT RECOMMENDED)
   # WING_AUTH=disabled
   ```

2. **Start with docker-compose:**
   ```bash
   cd apps/server
   docker-compose up -d
   ```

3. **Access the server:**
   - Navigate to `http://your-nas-ip:8080`
   - Login with credentials from `.env`

## Configuration

### Environment Variables

| Variable | Description | Default | Required |
|----------|-------------|---------|----------|
| `DATA_DIR` | Path to WingDrive data directory | `/data` (in Docker) | Yes (production) |
| `PORT` | HTTP server port | `8080` | No |
| `WING_AUTH` | Authentication credentials (format: `user:pass,user2:pass2`) | None | Recommended |
| `WING_P2P` | Enable P2P networking | `true` | No |
| `WING_WINGDROP_DIR` | Folder for files received with Wingdrop, unless the settings name one | `/data/Wingdrop` (in Docker), else Downloads | No |
| `WING_DAEMON_PORT` | Loopback port of the server's daemon, for `wing-server` and `wing` | `6969` (`6979` in the compose file) | No |
| `RUST_LOG` | Log level | `info,wing_core=debug` | No |

### Authentication

**IMPORTANT:** Always set `WING_AUTH` in production!

```bash
# Single user
WING_AUTH=admin:securepassword123

# Multiple users
WING_AUTH=admin:pass1,user:pass2,readonly:pass3

# Disable (NOT RECOMMENDED - only for trusted networks)
WING_AUTH=disabled
```

Uses HTTP Basic Authentication. The server will return `401 Unauthorized` if credentials don't match.

### Data Storage

The server stores all data in `DATA_DIR`:
```
$DATA_DIR/
├── daemon/
│   └── daemon.sock          # Unix socket for RPC
├── libraries/
│   └── *.winglibrary/         # Library databases
├── logs/                     # Application logs
└── current_library_id.txt   # Last opened library
```

**Docker volumes:** Mounted at `/data` inside the container.

### Wingdrop on a headless server

Received files go to `WING_WINGDROP_DIR`, which is `/data/Wingdrop` in the container and so on the
volume. A folder set in the web UI (Settings, Services) or with `wing settings` wins. To receive into
a folder of the host, mount it and name it:

```yaml
    volumes:
      - wingdrive-data:/data
      - /mnt/storage/drops:/drops
    environment:
      WING_WINGDROP_DIR: /drops
```

The container runs as uid 1000, so give that user write access: `sudo chown 1000:1000 /mnt/storage/drops`.
At startup the server logs the folder. It warns when it cannot write there, when little space is left, and
when the folder is inside the container, where files are lost when the container is recreated. `wing status`
and Settings, Services show the same.

An offer that cannot be stored is refused at once, and the sender sees why: the folder is not writable, or
the files do not fit with 256 MB to spare, counting what other accepted drops still have to write.

Nobody has to be signed in to receive from a device you trust. Any other device waits up to 5 minutes for an
answer, in the web UI or here:

```sh
docker compose exec wingdrive wing status
docker compose exec wingdrive wing network wingdrop pending
docker compose exec wingdrive wing network wingdrop accept <drop-id>
docker compose exec wingdrive wing network wingdrop peers
docker compose exec wingdrive wing network wingdrop trust <device> --yes
docker compose exec wingdrive wing settings set --wingdrop-destination /drops
```

Check the sender, the file names and the size before you accept. Pairing alone trusts nobody, and no
environment variable does. Keep the server authenticated, also on a private network: whoever signs in can
answer offers and choose whom to trust.

Images up to 3.17 could default to a folder outside the volume, and their `wing` did not find the daemon of the
compose file. Check `wing status` after the upgrade, and move files from the old folder before you recreate
the container.

## TrueNAS Setup

### Using TrueNAS SCALE (Docker)

1. **Navigate to Apps** in TrueNAS web UI
2. **Click "Launch Docker Image"**
3. **Configure:**
   - **Image:** Build locally or use pre-built image
   - **Port:** Map `8080` to host
   - **Volume:** Mount `/mnt/pool/wingdrive` to `/data`
   - **Environment:**
     - `WING_AUTH=admin:yourpassword`
     - `TZ=America/New_York` (your timezone)

4. **Add storage pools** (optional):
   - Mount your datasets as read-only volumes
   - Example: `/mnt/tank/photos` → `/photos` in container

### Manual Docker Run

```bash
docker run -d \
  --name wingdrive \
  --network host \
  -v /mnt/pool/wingdrive:/data \
  -v /mnt/pool/media:/media:ro \
  -e WING_AUTH=admin:password \
  -e TZ=UTC \
  --restart unless-stopped \
  ghcr.io/bernardopg/wingdrive/server:latest
```

## Building

```bash
# Build server (RPC only)
cargo build --release -p wing-server

# Run server
./target/release/wing-server --data-dir /path/to/data
```

You can connect with:
- `wing-cli` (CLI client)
- Custom HTTP clients via `/rpc`
- Tauri desktop app configured to connect to this server
- Future web UI (not yet implemented)

## Development Workflow

```bash
# Run server in dev mode
cargo run -p wing-server

# Server starts on http://localhost:8080
# Use wing-cli or custom client to interact with RPC endpoint
```

## API Endpoints

### `GET /health`
Health check endpoint.

**Response:** `200 OK` with body `"OK"`

### `POST /rpc`
JSON-RPC proxy to daemon.

**Request:**
```json
{
  "jsonrpc": "2.0",
  "id": 1,
  "method": "query:libraries.list",
  "params": { "include_stats": false }
}
```

**Response:**
```json
{
  "jsonrpc": "2.0",
  "id": 1,
  "result": [...]
}
```


## Comparison: Server vs Tauri

| Feature | Server | Tauri |
|---------|--------|-------|
| **Platform** | Linux/Docker | macOS/Windows/Linux |
| **UI** | None (RPC only) | Native webview |
| **Daemon** | Embedded in process | Spawned as child process |
| **Access** | Remote over HTTP | Local only |
| **Auth** | HTTP Basic Auth | Not needed (local) |
| **Use Case** | NAS, headless servers, CLI | Desktop workstations |

Both use the same WingDrive core!

## Troubleshooting

### Server won't start
- Check `DATA_DIR` exists and is writable
- Verify port 8080 is not in use: `lsof -i :8080`
- Check logs: `RUST_LOG=debug cargo run -p wing-server`

### Can't connect to daemon
- Ensure `daemon.sock` exists in `$DATA_DIR/daemon/`
- Check daemon logs in `$DATA_DIR/logs/`
- Try removing stale socket: `rm $DATA_DIR/daemon/daemon.sock`

### Authentication failing
- Verify `WING_AUTH` format: `username:password`
- Check browser is sending Basic Auth header
- Test with curl:
  ```bash
  curl -u admin:password http://localhost:8080/health
  ```

### Docker build failing
- Ensure you're building from repository root:
  ```bash
  docker build -f apps/server/Dockerfile .
  ```
- Check Docker has enough memory (4GB+ recommended)

## Contributing

The server app is part of the WingDrive v2 monorepo.

**Project structure:**
```
apps/server/
├── src/
│   └── main.rs          # Server implementation
├── Cargo.toml           # Dependencies
├── Dockerfile           # Container image
└── docker-compose.yml   # Docker setup
```

**Making changes:**
1. Server code: Edit `apps/server/src/main.rs`
2. Daemon integration: See `core/src/infra/daemon/`

## License

Apache-2.0 - See LICENSE file in repository root.
