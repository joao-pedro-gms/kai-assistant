import { describe, expect, it } from 'vitest';
import {
  armConfirm,
  cancelConfirm,
  confirmGate,
  doctorChecks,
  IDLE_GATE,
  statusRows,
  stringList,
  textOf,
} from './daemon';

describe('textOf', () => {
  it('espelha o fmt::text antigo', () => {
    expect(textOf('a')).toBe('a');
    expect(textOf(null)).toBe('');
    expect(textOf(undefined)).toBe('');
    expect(textOf(4242)).toBe('4242');
    expect(textOf(true)).toBe('true');
    expect(textOf({ a: 1 })).toBe('{"a":1}');
  });
});

describe('statusRows', () => {
  const status = {
    version: '0.1.0',
    protocol: 1,
    pid: 4242,
    uptime_secs: 3725,
    workspace: '/ws',
    socket: '/run/kai.sock',
    provider: 'mock',
    model: 'mock',
    providers: [
      { name: 'mock', kind: 'mock', configured_secret: true },
      { name: 'openai', kind: 'openai' },
    ],
    mcp_servers: ['fs'],
    counts: { sessions: 3, runs: 12, actions: 7, pending_approvals: 0, jobs: 1, extra: 9 },
  };

  it('formata a ficha técnica como KV (uptime vira duração)', () => {
    expect(statusRows(status)).toEqual([
      { key: 'Versão', value: '0.1.0' },
      { key: 'Protocolo', value: '1' },
      { key: 'PID', value: '4242' },
      { key: 'Ativo há', value: '1 h 2 min' },
      { key: 'Workspace', value: '/ws' },
      { key: 'Socket', value: '/run/kai.sock' },
      { key: 'Provedor', value: 'mock' },
      { key: 'Modelo', value: 'mock' },
      { key: 'Provedores', value: 'mock (mock)\nopenai (openai)' },
      { key: 'Servidores MCP', value: 'fs' },
      { key: 'Sessões', value: '3' },
      { key: 'Execuções', value: '12' },
      { key: 'Ações', value: '7' },
      { key: 'Aprovações pendentes', value: '0' },
      { key: 'Jobs ativos', value: '1' },
      { key: 'Contagem: extra', value: '9' },
    ]);
  });

  it('ignora campo vazio e mostra escalar extra que vier', () => {
    expect(statusRows({ version: '', socket: '/s', canal: 'x', capabilities: { a: 1 } })).toEqual([
      { key: 'Socket', value: '/s' },
      { key: 'canal', value: 'x' },
    ]);
  });

  it('lista vazia vira "nenhum", como na GUI antiga', () => {
    expect(statusRows({ providers: [], mcp_servers: [] })).toEqual([
      { key: 'Provedores', value: 'nenhum' },
      { key: 'Servidores MCP', value: 'nenhum' },
    ]);
  });

  it('resposta inesperada não quebra', () => {
    expect(statusRows(null)).toEqual([]);
    expect(statusRows('texto')).toEqual([]);
    expect(statusRows(undefined)).toEqual([]);
  });
});

describe('doctorChecks', () => {
  it('deriva ok/erro/aviso dos campos reais do relatório', () => {
    const checks = doctorChecks({
      socket: '/run/kai.sock',
      socket_exists: true,
      workspace: '/ws',
      workspace_exists: false,
      db: '/ws/kai.db',
      memory: { files: 3, chunks: 42, embedding_model: null },
      skills: 2,
      policy_rules: 5,
      providers: [
        { name: 'mock', kind: 'mock', configured_secret: true },
        { name: 'openai', kind: 'openai', configured_secret: false },
        { name: 'ollama', kind: 'ollama' },
      ],
      mcp_servers: [],
      warnings: ['algo estranho'],
    });
    expect(checks).toEqual([
      { label: 'Socket', status: 'ok', value: '/run/kai.sock' },
      { label: 'Workspace', status: 'error', value: '/ws (não existe)' },
      { label: 'Banco de dados', status: 'info', value: '/ws/kai.db' },
      { label: 'Memória', status: 'info', value: '3 arquivo(s), 42 trecho(s)' },
      { label: 'Modelo de embeddings', status: 'warn', value: 'não configurado' },
      { label: 'Provedor mock', status: 'ok', value: 'mock — chave configurada' },
      { label: 'Provedor openai', status: 'warn', value: 'openai — sem chave' },
      { label: 'Provedor ollama', status: 'info', value: 'ollama' },
      { label: 'Skills', status: 'info', value: '2 carregada(s)' },
      { label: 'Regras de política', status: 'info', value: '5' },
      { label: 'Servidores MCP', status: 'info', value: 'nenhum' },
      { label: 'Aviso do daemon', status: 'warn', value: 'algo estranho' },
    ]);
  });

  it('embedding configurado é ok; caminho sem *_exists é só informação', () => {
    expect(
      doctorChecks({ socket: '/s', memory: { files: 0, chunks: 0, embedding_model: 'text-embedding-3-small' } }),
    ).toEqual([
      { label: 'Socket', status: 'info', value: '/s' },
      { label: 'Memória', status: 'info', value: '0 arquivo(s), 0 trecho(s)' },
      { label: 'Modelo de embeddings', status: 'ok', value: 'text-embedding-3-small' },
    ]);
  });

  it('resposta inesperada não quebra', () => {
    expect(doctorChecks(null)).toEqual([]);
    expect(doctorChecks({})).toEqual([]);
  });
});

describe('stringList', () => {
  it('lê listas de texto e tolera o resto', () => {
    expect(stringList({ warnings: ['a', 'b'] }, 'warnings')).toEqual(['a', 'b']);
    expect(stringList({ warnings: ['a', 2] }, 'warnings')).toEqual(['a', '2']);
    expect(stringList({}, 'warnings')).toEqual([]);
    expect(stringList(null, 'warnings')).toEqual([]);
  });
});

describe('portão de confirmação (shutdown/reload)', () => {
  it('confirmar sem armar nunca dispara — o daemon não recebe o comando', () => {
    expect(confirmGate(IDLE_GATE)).toEqual({ fire: false, gate: 'idle' });
  });

  it('armar e confirmar dispara uma única vez e volta ao idle', () => {
    const armed = armConfirm();
    expect(armed).toBe('confirming');
    const first = confirmGate(armed);
    expect(first).toEqual({ fire: true, gate: 'idle' });
    // Segundo clique acidental, já desarmado, não dispara de novo.
    expect(confirmGate(first.gate).fire).toBe(false);
  });

  it('cancelar desarma: confirmar depois do cancelamento não dispara', () => {
    const gate = cancelConfirm();
    expect(confirmGate(gate)).toEqual({ fire: false, gate: 'idle' });
    expect(confirmGate(armConfirm()).fire).toBe(true);
    expect(confirmGate(cancelConfirm()).fire).toBe(false);
  });
});
