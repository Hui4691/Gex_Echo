"""A local client labels the caller once. No listener, network or account setup."""

from dataclasses import dataclass

from .service import Service


@dataclass(frozen=True)
class Client:
    service: Service
    actor: str = "local"

    def call(self, command, **payload):
        return self.service.call(self.actor, command, payload)
