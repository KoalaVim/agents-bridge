# Spec Delta

## Purpose

Defines how clients that can only speak HTTP use the bridge protocol: a streaming route for incoming messages, a post route for outgoing ones, client-id sessions, and the access rules that keep browsers out.

## ADDED Requirements

### Requirement: Stream route
`GET /v1/stream?client=<id>` SHALL answer 200 with content type `application/x-ndjson`, and write events and daemon-to-client requests one JSON message per line. The server SHALL end the stream after 50 s. A new stream for the same client id SHALL replace the open one.

#### Scenario: Stream lifetime
- **WHEN** a client keeps a stream open
- **THEN** the server ends it after 50 s

#### Scenario: Replacement
- **WHEN** a second stream opens for the same client id
- **THEN** the first stream is ended, and new messages go to the second

### Requirement: Queuing between streams
Messages for an HTTP session that arrive while no stream is open SHALL be queued and flushed, in order, on the next stream.

#### Scenario: Event during reconnect
- **WHEN** a draft changes between a stream ending and the next one opening
- **THEN** the next stream delivers that `draft.changed` first

### Requirement: RPC route
`POST /v1/rpc?client=<id>` SHALL take one message as the body. A `req` SHALL be answered with its `res` as the 200 body. A `res` (a reply to a daemon request) SHALL be answered with `{"ok":true}`. Bad JSON SHALL get 400, and a body over 4 MiB SHALL get 413.

#### Scenario: Request
- **WHEN** a client posts a `draft.get` request
- **THEN** the HTTP response body is the `res` for that id

#### Scenario: Oversized body
- **WHEN** a client posts 5 MiB
- **THEN** the response status is 413

### Requirement: Client id and routes
A client id SHALL match `^[A-Za-z0-9_.:-]{1,128}$`, otherwise the request gets 400. Any path other than the two routes SHALL get 404.

#### Scenario: Bad client id
- **WHEN** a request uses `client=a b`
- **THEN** the status is 400

#### Scenario: Unknown path
- **WHEN** a client requests `GET /`
- **THEN** the status is 404

### Requirement: Session lifecycle
One client id SHALL be one session. A stream opened before `hello` SHALL create the session, and nothing SHALL be sent on it until `hello` succeeds. The first posted message SHALL be `hello`. The session SHALL end 10 s after the later of: its last stream closed, its last POST was answered. A POST awaiting its reply SHALL keep the session alive.

#### Scenario: Stream before hello
- **WHEN** a client opens a stream, then posts `hello`, then subscribes
- **THEN** events for the subscribed agent arrive on the already-open stream

#### Scenario: Long POST keeps session
- **WHEN** a client with no stream posts `agent.submit`, and the reply takes 12 s
- **THEN** the session is still alive when the reply is sent

#### Scenario: Linger end
- **WHEN** a session's stream closed and its last POST was answered 10 s ago
- **THEN** the session ends: its claims and registrations are removed

### Requirement: Bearer token
Every HTTP request SHALL carry `Authorization: Bearer <token>`, compared in constant time. A missing or wrong token SHALL get 401, and no session SHALL be created.

#### Scenario: Missing token
- **WHEN** a client opens a stream without `Authorization`
- **THEN** the status is 401 and no session exists for that client id

### Requirement: Host check
A request's `Host` SHALL be `127.0.0.1:<port>` or `localhost:<port>`, otherwise the request gets 403.

#### Scenario: DNS rebinding
- **WHEN** a request arrives with a valid token and `Host: evil.example:51234`
- **THEN** the status is 403

### Requirement: Origin refused
Any HTTP request carrying an `Origin` header SHALL be refused with 403.

#### Scenario: Browser fetch
- **WHEN** a request carries a valid token, a valid Host and `Origin: http://localhost:3000`
- **THEN** the status is 403

### Requirement: No CORS
The server SHALL NOT send any `Access-Control-*` header, on any response.

#### Scenario: Preflight
- **WHEN** a client sends `OPTIONS /v1/rpc`
- **THEN** the response carries no `Access-Control-*` header

### Requirement: Identical events across transports
An HTTP session SHALL receive the same events and daemon-to-client requests, in the same order, as a JSON-lines session with the same subscriptions and role.

#### Scenario: Side by side
- **WHEN** one JSON-lines client and one HTTP client both subscribe to `app:t1` and a third client writes its draft twice
- **THEN** both receive two `draft.changed` events with identical data, in the same order
