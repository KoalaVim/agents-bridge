# Spec Delta

## REMOVED Requirements

### Requirement: HTTP not yet served
**Reason**: HTTP is now served on letter-first connections. See the `http-transport` capability.
**Migration**: None for clients: a client that previously got a closed connection now gets HTTP responses.
