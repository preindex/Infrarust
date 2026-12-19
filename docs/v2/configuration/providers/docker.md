---
title: Docker Provider
description: Auto-discover Minecraft servers from Docker containers using labels, with real-time updates when containers start or stop.
---

# Docker Provider

The Docker provider discovers Minecraft servers from running containers. Add `infrarust.*` labels to your containers and Infrarust registers them automatically. When a container starts or stops, the proxy updates its routing table in real time.

## Enabling the provider

Add a `[docker]` section to your `infrarust.toml`:

```toml
[docker]
```

All fields have defaults. Infrarust connects to the local Docker socket and starts scanning for labeled containers.

With an empty `[docker]` section, a container is only routed at `<container_name>.docker.local`, and a container whose `infrarust.domains` label claims any other domain is not routed at all. To let containers choose their own domains with that label, list those domains in [`allowed_domains`](#domain-allowlist).

### Provider options

| Field | Type | Default | Description |
|-------|------|---------|-------------|
| `mode` | `"container"` or `"swarm"` | `"container"` | `container` discovers standalone containers. `swarm` discovers Swarm services (see [Swarm mode](#swarm-mode)). |
| `endpoint` | string | `"unix:///var/run/docker.sock"` | Docker daemon to connect to. Use `tcp://host:2375` for remote daemons. The scheme (`unix://`, `tcp://` or `http://`) is required. Infrarust always connects to this value and does not read `DOCKER_HOST`. |
| `network` | string | none | In `container` mode: preferred network for address resolution. In `swarm` mode: the overlay network whose service VIP is the backend address. **Required** in `swarm` mode. |
| `poll_interval` | duration | `"30s"` | `container` mode: how often to rescan labelled containers, in addition to the event stream. A resync also runs as soon as the event stream connects, so containers already running are picked up even if Docker was unreachable during startup. `swarm` mode: interval between full service snapshots, which are authoritative. |
| `reconnect_delay` | duration | `"5s"` | Initial delay before reconnecting after a daemon disconnection. |
| `allowed_domains` | string array | `[]` | Domains containers may claim with the `infrarust.domains` label. Entries accept `*` and `?`. See [Domain allowlist](#domain-allowlist). |
| `inherit_forwarding` | bool | `false` | Let containers inherit the proxy-wide `[forwarding]` mode and its secret. See [Forwarding inheritance](#forwarding-inheritance). |

Full example:

```toml
[docker]
endpoint = "unix:///var/run/docker.sock"
network = "minecraft"
poll_interval = "30s"
reconnect_delay = "5s"
allowed_domains = ["mc.example.com", "*.mc.example.com"]
inherit_forwarding = false
```

## Domain allowlist

A container can only claim a domain through `infrarust.domains` if that domain matches an entry of `allowed_domains`. The list is empty by default, so no label domain is accepted until you add it. Matching ignores case, and entries accept `*` (any run of characters) and `?` (one character):

```toml
[docker]
allowed_domains = ["play.example.com", "*.mc.example.com"]
```

The automatic domain `<container_name>.docker.local` is always allowed for the container that carries that name, with or without an allowlist.

If a label holds a wildcard domain such as `*.mc.example.com`, the allowlist must contain that same pattern as an entry. A broader entry does not admit a wildcard label.

A container that claims at least one domain outside the list is not routed at all, including for its other domains. Infrarust logs a warning with the line that would admit it, built from your current entries plus the refused domains:

```
WARN container not routed: its infrarust.domains label claims domains outside the allowlist. To allow them, set this line in [docker]: allowed_domains = ["play.example.com", "survival.example.com"]
```

The warning is logged once per container, not on every rescan. `[docker]` is part of `infrarust.toml`, so restart the proxy after you change the list.

## Forwarding inheritance

Containers do not inherit the proxy-wide [`[forwarding]`](../proxy-forwarding.md) mode. Each discovered server gets `forwarding_mode = "none"`, so the forwarding secret is never sent to a backend only because it carries `infrarust.*` labels.

If `[forwarding]` selects a mode other than `none` and a container uses an intercepted proxy mode (`client_only` or `offline`), Infrarust logs one warning while `inherit_forwarding` is `false`: the container gets no player forwarding, and a backend that expects it rejects every player.

To give containers the proxy-wide mode and its secret, set:

```toml
[docker]
inherit_forwarding = true
```

Only enable this if you trust everyone who can start a labeled container on that Docker daemon.

Only containers on `client_only` or `offline` inherit the mode. A container on `passthrough` (the default), `zero_copy` or `server_only` keeps `forwarding_mode = "none"` and is still routed, because those proxy modes relay the login untouched and the proxy cannot vouch for the player. If `[forwarding]` selects a mode other than `none`, Infrarust logs one warning for the first such container:

```
WARN container mc-survival and any other container on Passthrough or another proxy mode that relays logins untouched get no player forwarding, although [docker] sets inherit_forwarding = true and [forwarding] selects Velocity: the proxy cannot vouch for a player it does not log in. Only containers labelled infrarust.proxy_mode=client_only or offline inherit the mode
```

`INFRARUST_DOCKER_MODE` and `INFRARUST_DOCKER_NETWORK` can override those two
settings at startup. This is useful when the main TOML file is mounted as an
immutable secret. The mode accepts `container` or `swarm`; Swarm mode still
requires a network, from TOML or the environment.

## Container labels

Infrarust scans for containers with the label `infrarust.enable=true`. All other labels are optional.

| Label | Type | Default | Description |
|-------|------|---------|-------------|
| `infrarust.enable` | `"true"` | required | Must be `"true"` for the container to be discovered. |
| `infrarust.domains` | comma-separated | `<container_name>.docker.local` | Domains that route to this server. Each one must match [`allowed_domains`](#domain-allowlist). |
| `infrarust.port` | integer | `25565` | Minecraft port inside the container. |
| `infrarust.proxy_mode` | string | `passthrough` | One of: `passthrough`, `client_only`, `offline`, `server_only`, `zero_copy`. |
| `infrarust.send_proxy_protocol` | `"true"` or `"1"` | `false` | Send PROXY protocol headers to the backend. |
| `infrarust.name` | string | none | Human-readable name for server switching. |
| `infrarust.network` | string | none | Network group for server switching. |
| `infrarust.motd.text` | string | none | Custom MOTD text shown in the server list. |

If you omit `infrarust.domains`, the container name becomes the domain with a `.docker.local` suffix. A container named `mc-survival` gets the domain `mc-survival.docker.local`.

## Address resolution

Infrarust resolves the container address in this order:

1. The IP from the preferred Docker network (set via `network` in `[docker]` config). If `network` is not set or gives no IP, the IP of the first of the container's networks, by name in alphabetical order, that has one. The IP is combined with `infrarust.port` (default 25565) to form the backend address.
2. The host port the daemon published for `infrarust.port` (for example `25566:25565`). The backend address is then the published host IP and host port. A port published on `0.0.0.0` is reached through `127.0.0.1`, which only works when Infrarust runs on the Docker host itself.

Infrarust never uses the container name as a hostname. A container with no network IP and no published port for `infrarust.port` is not routed, and a warning is logged once:

```
WARN container not routed: it has no network IP and does not publish port 25565
```

This is the case for containers running with `network_mode: host`: Docker reports no IP and no published ports for them. Declare those servers in a [server file](./file.md) instead.

## docker-compose examples

Every domain used in an `infrarust.domains` label below must match an entry of `allowed_domains`, or the container is not routed.

### Single server

```yaml
services:
  infrarust:
    image: ghcr.io/shadowner/infrarust:latest
    ports:
      - "25565:25565"
    volumes:
      - /var/run/docker.sock:/var/run/docker.sock:ro
      - ./infrarust.toml:/app/config/infrarust.toml:ro
    restart: unless-stopped

  mc-survival:
    image: itzg/minecraft-server
    environment:
      EULA: "TRUE"
      TYPE: "PAPER"
    labels:
      infrarust.enable: "true"
      infrarust.domains: "survival.example.com"
    restart: unless-stopped
```

The matching `infrarust.toml`:

```toml
[docker]
allowed_domains = ["survival.example.com"]
```

With this setup, players connecting to `survival.example.com` are routed to the `mc-survival` container on port 25565. No static server config files needed.

### Multiple servers on a shared network

```yaml
networks:
  minecraft:
    driver: bridge

services:
  infrarust:
    image: ghcr.io/shadowner/infrarust:latest
    ports:
      - "25565:25565"
    volumes:
      - /var/run/docker.sock:/var/run/docker.sock:ro
      - ./infrarust.toml:/app/config/infrarust.toml:ro
    networks:
      - minecraft
    restart: unless-stopped

  lobby:
    image: itzg/minecraft-server
    environment:
      EULA: "TRUE"
    labels:
      infrarust.enable: "true"
      infrarust.domains: "mc.example.com"
      infrarust.proxy_mode: "client_only"
      infrarust.network: "main"
    networks:
      - minecraft
    restart: unless-stopped

  survival:
    image: itzg/minecraft-server
    environment:
      EULA: "TRUE"
      TYPE: "PAPER"
      DIFFICULTY: "hard"
    labels:
      infrarust.enable: "true"
      infrarust.domains: "survival.mc.example.com"
      infrarust.proxy_mode: "client_only"
      infrarust.network: "main"
      infrarust.motd.text: "§aSurvival §7| §fWelcome!"
    networks:
      - minecraft
    restart: unless-stopped

  creative:
    image: itzg/minecraft-server
    environment:
      EULA: "TRUE"
      TYPE: "PAPER"
      GAMEMODE: "creative"
    labels:
      infrarust.enable: "true"
      infrarust.domains: "creative.mc.example.com"
      infrarust.proxy_mode: "client_only"
      infrarust.network: "main"
      infrarust.port: "25565"
    networks:
      - minecraft
    restart: unless-stopped
```

The matching `infrarust.toml`:

```toml
[docker]
network = "minecraft"
allowed_domains = ["mc.example.com", "*.mc.example.com"]
```

Setting `network = "minecraft"` tells Infrarust to prefer IPs from the `minecraft` Docker network when resolving container addresses. This avoids issues with containers that are attached to multiple networks.

### Custom port

If your server runs on a non-standard port inside the container:

```yaml
  modded:
    image: itzg/minecraft-server
    environment:
      EULA: "TRUE"
      SERVER_PORT: "25566"
    labels:
      infrarust.enable: "true"
      infrarust.domains: "modded.example.com"
      infrarust.port: "25566"
```

```toml
[docker]
allowed_domains = ["modded.example.com"]
```

### PROXY protocol

If your backend expects PROXY protocol headers (for IP forwarding):

```yaml
  backend:
    image: itzg/minecraft-server
    labels:
      infrarust.enable: "true"
      infrarust.domains: "play.example.com"
      infrarust.send_proxy_protocol: "true"
```

## Swarm mode

Set `mode = "swarm"` to discover Docker Swarm services instead of standalone containers. Infrarust reads the labels of each **service** (its `Spec.Labels`, which is what Compose writes from `deploy.labels`) and routes to the service's **VIP** on the overlay network named by `network`. Routing goes through the VIP, so you do not need to know which node or task runs the server.

```toml
[docker]
mode = "swarm"
network = "mc-overlay"
```

Infrarust must run on a Swarm **manager** node, because it uses the manager API. It must also be attached to the same overlay network as the Minecraft services, so that the VIP is reachable.

### Stack example

```yaml
services:
  infrarust:
    image: ghcr.io/shadowner/infrarust:latest
    ports:
      - "25565:25565"
    volumes:
      - ./infrarust.toml:/app/infrarust.toml:ro
      - /var/run/docker.sock:/var/run/docker.sock:ro
    networks:
      - mc-overlay
    deploy:
      placement:
        constraints:
          - node.role == manager

  mc-survival:
    image: itzg/minecraft-server
    environment:
      EULA: "TRUE"
    networks:
      - mc-overlay
    deploy:
      replicas: 1
      update_config:
        order: stop-first
      labels:
        infrarust.enable: "true"
        infrarust.domains: "survival.example.com"
        infrarust.port: "25565"
        infrarust.proxy_mode: "client_only"
        infrarust.motd.text: "Survival"

networks:
  mc-overlay:
    name: mc-overlay
    driver: overlay
```

Set `name:` on the network, as above, so that the configured `network` matches the real overlay name. Without it, Compose prefixes the name with the stack name (for example `mystack_mc-overlay`).

::: warning
Put the labels under `deploy.labels`, not the top-level `labels:` key. In swarm mode Infrarust reads only service labels, and a top-level `labels:` entry only sets container labels, which swarm mode ignores.
:::

### Supported and skipped services

Infrarust registers each labelled service that it can route safely. It skips the rest, logs the reason once per change, and keeps polling:

| Service shape | Result |
|---------------|--------|
| Replicated, 0 or 1 replica, VIP on the configured overlay | Registered. Zero-replica services are registered too, and connections fail until they are scaled up. |
| 2 or more replicas | Skipped. |
| `global` mode | Skipped. |
| Replicated or global jobs | Skipped. |
| `endpoint_mode: dnsrr` | Skipped (no VIP). |
| `update_config.order: start-first` | Skipped, because two backends can briefly overlap. Use `stop-first`. |
| Not attached to the configured overlay | Skipped. |
| Server name has characters other than `a-z`, `0-9`, `_`, `-`, `.` | Skipped. Set `infrarust.name` to a valid name. |

The poll is authoritative. A service that stops matching (for example, it is scaled to two replicas) is removed from routing. If a poll fails, for example because the node is not a manager, the proxy keeps the routes it already has and logs a warning.

The provider ID for a swarm service is `docker@swarm:<service-id>`, which stays the same when the service is renamed.

### Service labels

These labels go under `deploy.labels`. They are the container labels above, plus the service-level settings below.

| Label | Type | Default | Description |
|-------|------|---------|-------------|
| `infrarust.enable` | `"true"` | required | Opts the service in. |
| `infrarust.domains` | comma-separated | `<service_name>.docker.local` | Domains that route to this server. |
| `infrarust.port` | integer | `25565` | Minecraft port inside the service's containers. |
| `infrarust.name` | string | service name | Server name. Only `a-z`, `0-9`, `_`, `-`, `.` are allowed. |
| `infrarust.proxy_mode` | string | `passthrough` | One of: `passthrough`, `client_only`, `offline`, `server_only`, `zero_copy`. |
| `infrarust.send_proxy_protocol` | `"true"` or `"1"` | `false` | Send PROXY protocol headers to the backend. |
| `infrarust.network` | string | none | Switch network group, for server switching. |
| `infrarust.forwarding_mode` | string | none | One of: `none`, `bungeecord`, `bungeeguard`, `velocity`. |
| `infrarust.domain_rewrite` | string | `none` | `none`, `from_backend`, or an explicit domain. |
| `infrarust.balance` | string | `first_available` | One of: `first_available`, `round_robin`, `least_conn`. |
| `infrarust.max_players` | integer | `0` (unlimited) | Maximum player count. |
| `infrarust.limbo_handlers` | comma-separated | none | Limbo handler IDs, run in order. |
| `infrarust.timeouts.connect` / `.read` / `.write` | duration (`"5s"`) | global defaults | Per-server timeouts. |
| `infrarust.motd.text` | string | none | MOTD for the `online` state (alias for `infrarust.motd.online.text`). |
| `infrarust.motd.<state>.text` | string | none | MOTD for `online`, `sleeping`, `starting`, `crashed`, `stopping`, or `unreachable`. |
| `infrarust.motd.<state>.version_name` | string | none | Version name shown with that MOTD state. |
| `infrarust.motd.<state>.max_players` | integer | none | Player count shown with that MOTD state. |
| `infrarust.swarm.scale` | `"true"` | disabled | Explicitly opts this service into singleton scale-to-zero management. |
| `infrarust.swarm.idle_timeout` | duration | `"5m"` | Idle time before the service scales from one replica to zero. |
| `infrarust.swarm.min_uptime` | duration | `"0s"` | Minimum time online before idle scale-down is allowed. |
| `infrarust.swarm.cooldown` | duration | `"0s"` | Minimum time after the last scale action before scale-down. |
| `infrarust.swarm.min_replicas` | `0` or `1` | `0` | Set to `1` to disable scale-to-zero. |
| `infrarust.swarm.max_replicas` | `1` | `1` | Must remain `1`; stateful Minecraft services are never scaled out. |
| `infrarust.swarm.wake_timeout` | duration | `"60s"` | Maximum time a joining player waits for readiness. |
| `infrarust.swarm.readiness_timeout` | duration | `"3s"` | Timeout for each Minecraft status probe to the service VIP. |
| `infrarust.swarm.shutdown_timeout` | duration | `"30s"` | Maximum wait for old tasks to stop after scaling down. |

An invalid value is logged and ignored. Only that setting falls back to its default. Labels never carry secrets: credentials and favicon data cannot be set from labels, so put them in the server config file instead. `infrarust.swarm.scale: "true"` is the only opt-in to autoscaling; discovery creates a `DockerSwarm` manager config using the service's immutable ID, the configured Docker endpoint, and the overlay network ID. This lets a service be discovered and woken from zero replicas without a per-server TOML file. A join holds demand while the service starts, and the manager only reports it ready after a Minecraft status ping succeeds.

### Swarm example with service labels

```yaml
  mc-creative:
    image: itzg/minecraft-server
    environment:
      EULA: "TRUE"
      GAMEMODE: "creative"
    networks:
      - mc-overlay
    deploy:
      replicas: 1
      update_config:
        order: stop-first
      labels:
        infrarust.enable: "true"
        infrarust.domains: "creative.example.com"
        infrarust.proxy_mode: "client_only"
        infrarust.network: "main"
        infrarust.forwarding_mode: "velocity"
        infrarust.max_players: "100"
        infrarust.timeouts.connect: "3s"
        infrarust.motd.text: "§bCreative"
        infrarust.motd.sleeping.text: "§7Sleeping, join to wake up"
        infrarust.motd.sleeping.version_name: "Creative"
        infrarust.swarm.scale: "true"
        infrarust.swarm.idle_timeout: "10m"
        infrarust.swarm.min_uptime: "2m"
        infrarust.swarm.cooldown: "1m"
```

## How discovery works

In `container` mode (the default), on startup Infrarust lists all running containers with `infrarust.enable=true` and registers them. It then subscribes to the Docker event stream and reacts to six events: `start`, `stop`, `die`, `destroy`, `pause`, and `unpause`.

When a container starts or unpauses, Infrarust inspects it, parses the labels, resolves the address, and adds it to the router. When a container stops, dies, pauses, or is destroyed, Infrarust removes it.

If the connection to the Docker daemon drops, Infrarust reconnects with exponential backoff (starting at `reconnect_delay`, capping at 60 seconds). After reconnecting, it re-scans all containers to catch any changes that happened while disconnected.

::: warning
The Docker feature must be compiled in. If you see the warning "docker configuration found but docker feature is not enabled, ignoring", rebuild Infrarust with the `docker` feature flag. The official Docker image includes it by default.
:::

## Mixing providers

Docker and file providers work side by side. You can define some servers as `.toml` files in `servers/` and discover others from Docker containers. Both feed into the same routing table.

::: tip
Docker-discovered servers get a provider ID in the format `docker@<container_name>`. Swarm services get `docker@swarm:<service-id>`. File-based servers use `file@<filename>`. These IDs are visible in logs and the console.
:::
