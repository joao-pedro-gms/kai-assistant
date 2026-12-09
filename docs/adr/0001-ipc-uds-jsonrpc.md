# ADR-0001: IPC daemon↔clientes sobre Unix socket com JSON-RPC, lease e replay

Status: accepted (default da sabatina, ratificar antes de codar)

Decidimos Unix Domain Socket em `$XDG_RUNTIME_DIR/kai/daemon.sock` (diretório 0700, UID conferido por `SO_PEERCRED`) com mensagens JSON-RPC 2.0 enquadradas por comprimento, tipos compartilhados via crate `kai-protocol`, eventos de Sessão com `seq` monotônico e replay por `last_seq`, e lease de direção por Sessão (um cliente dirige, os demais observam). gRPC/tonic foi rejeitado por custo de HTTP/2+protobuf+codegen entre processos do mesmo usuário — streaming, tipos e resume já são cobertos por notificações+banco local; D-Bus foi rejeitado por ergonomia e limites inadequados para chat com streaming e aprovações.

Considered Options: gRPC/tonic; D-Bus (`org.freedesktop.*`) como barramento principal; socket + bincode (binário rejeitado: depurabilidade e evolução aditiva piores que JSON para um protocolo local pequeno).

Consequences: clientes Rust compartilham tipos sem codegen; todo o desenho de reconexão/replay/lease é responsabilidade nossa desde o dia 1; D-Bus continua sendo usado apenas para serviços de desktop (segredos, notificações, portal, tray).
