# ADR-0007: Extensões WASM em Wasmtime + WIT próprio (Extism rejeitado); autoria com aprovação e hash

Status: accepted (default da sabatina, ratificar antes de codar) — implementação na Fase 7

Extensões rodam em Wasmtime com Component Model, atrás de um mundo WIT mínimo próprio (`kai:host`/`kai:tools`) em vez de WASI genérica: nenhuma autoridade ambiente, apenas as Capacidades do manifesto aprovado, concedidas na linkagem e limitadas por fuel/epoch/memória em runtime. Extism foi rejeitado porque seu ABI JSON/framework viraria API pública permanente a duas camadas do motor. O pipeline de autoria pelo agente é em estágios auditados — proposta, build isolado sem rede por padrão, testes em sandbox, aprovação humana do pacote (fonte+binário+manifesto), carga fixada por hash; um byte diferente é um pacote novo exigindo nova aprovação.

Considered Options: Extism (PDK amigável, ABI público prematuro); WASI genérica para as extensões (autoridade ambiente ampla demais — exatamente o que capability-based security evita); carga de extensão gerada sem aprovação (auto-modificação pelo agente: inaceitável).

Consequences: gerar componentes `wasm32-wasip2` confiáveis via agente é o risco técnico da Fase 7 — templates e harness de teste são parte do trabalho; se o spike mostrar inviabilidade, Extism pode ser reavaliado com o custo de ABI conhecido; até a Fase 7 não existe superfície WASM no produto.
