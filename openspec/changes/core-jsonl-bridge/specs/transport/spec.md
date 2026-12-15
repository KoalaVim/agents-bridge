# Spec Delta

## Purpose

Defines how clients reach the bridge: a single loopback TCP listener, how a connection's protocol is chosen, the JSON-lines framing, and the token boundary that keeps other local processes out.

## ADDED Requirements

### Requirement: Loopback listener
The server SHALL listen on one TCP socket bound to `127.0.0.1` on an OS-chosen port, and SHALL NOT bind any other address.

#### Scenario: Bind address
- **WHEN** the server is running
- **THEN** its only listening socket is `127.0.0.1:<port>`, with `<port>` as written in `bridge.json`

### Requirement: First-byte protocol selection
The server SHALL choose a connection's protocol from its first non-whitespace byte: `{` selects JSON lines, and an ASCII letter selects HTTP. Any other byte closes the connection. A connection that sends no byte within 5 s SHALL be closed.

#### Scenario: Garbage first byte
- **WHEN** a client connects and sends `\x00`
- **THEN** the server closes the connection

#### Scenario: Silent client
- **WHEN** a client connects and sends nothing for 5 s
- **THEN** the server closes the connection

#### Scenario: Leading whitespace
- **WHEN** a client sends `\n {"t":"req",...}`
- **THEN** the connection is treated as JSON lines

### Requirement: JSON-lines framing
A JSON-lines connection SHALL be full duplex: each message is one JSON object on one line ending in `\n`, and blank lines are ignored. One connection SHALL be one session.

#### Scenario: Two requests on one connection
- **WHEN** a client sends two requests without waiting
- **THEN** both get replies on the same connection, matched by `id`

### Requirement: Non-JSON lines
A line that is not JSON SHALL be answered with `{"t":"res","id":null,"ok":false,"error":{"code":"bad_request","message":"not JSON"}}`, and the connection SHALL stay open.

#### Scenario: Bad line then good line
- **WHEN** a client sends `{oops` and then a valid request
- **THEN** it gets the `not JSON` error, and then a normal reply to the valid request

### Requirement: Line limit
A connection whose unterminated line buffer grows past 4 MiB SHALL be closed.

#### Scenario: Oversized line
- **WHEN** a client sends 5 MiB without a newline
- **THEN** the server closes the connection

### Requirement: Token check on JSON lines
The token SHALL be checked from `hello.args.token`, compared in constant time. A missing or wrong token SHALL get an `unauthorized` reply, after which the connection is closed.

#### Scenario: Wrong token
- **WHEN** a client sends `hello` with a wrong token
- **THEN** it receives an `unauthorized` error and the connection closes

### Requirement: HTTP not yet served
Until HTTP is supported, a connection whose first byte selects HTTP SHALL be closed without a reply.

#### Scenario: HTTP request
- **WHEN** a client sends `GET /v1/stream HTTP/1.1`
- **THEN** the connection is closed
