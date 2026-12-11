import { describe, expect, it, vi } from 'vitest';
import { handleInboundEvent } from './store';

describe('handleInboundEvent', () => {
  it('payload inválido (null) é ignorado sem derrubar o listener', () => {
    const onApprovalRequested = vi.fn();
    expect(() => handleInboundEvent(null, onApprovalRequested)).not.toThrow();
    expect(onApprovalRequested).not.toHaveBeenCalled();
  });

  it('formas inválidas são ignoradas sem exceção', () => {
    const onApprovalRequested = vi.fn();
    const invalidos: unknown[] = [
      undefined,
      'approval.requested',
      42,
      true,
      [],
      {},
      { kind: 42 },
      { kind: null },
      { payload: { kind: 'approval.requested' } },
    ];
    for (const payload of invalidos) {
      expect(() => handleInboundEvent(payload, onApprovalRequested)).not.toThrow();
    }
    expect(onApprovalRequested).not.toHaveBeenCalled();
  });

  it('approval.requested avisa uma vez; outros kinds são ignorados', () => {
    const onApprovalRequested = vi.fn();
    handleInboundEvent({ kind: 'approval.requested' }, onApprovalRequested);
    expect(onApprovalRequested).toHaveBeenCalledTimes(1);
    handleInboundEvent({ kind: 'turn.finished' }, onApprovalRequested);
    expect(onApprovalRequested).toHaveBeenCalledTimes(1);
  });
});
