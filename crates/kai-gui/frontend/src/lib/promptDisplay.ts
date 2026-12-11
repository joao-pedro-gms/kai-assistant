// Prompt do usuário no transcript: o daemon expande `/skill` e `@arquivo`
// antes de persistir o turno (ADR-0017/0019). Para o modelo o bloco completo
// importa; para quem lê a conversa, não — mostramos a referência curta e
// escondemos o conteúdo injetado. O texto original continua nos bastidores.

/** `@arquivo`, `@pasta` e `/skill` no formato que o compose grava. */
const FILE_BLOCK = /<<<@arquivo ([^\s(]+)[^>]*>>>[\s\S]*?<<<@\/arquivo>>>/g;
const DIR_BLOCK = /<<<@pasta (.*?) \(listagem[^>]*>>>[\s\S]*?<<<@\/pasta>>>/g;
const SKILL_BLOCK = /<<<skill ([^\s(]+)[^>]*>>>[\s\S]*?<<<\/skill>>>/g;

/**
 * Troca cada bloco expandido pela referência curta que o usuário digitou.
 * Se o texto não tiver blocos, devolve-o como veio (preservando quebras).
 */
export function compactPrompt(text: string): string {
  if (!text.includes('<<<')) return text;
  const compact = text
    .replace(FILE_BLOCK, '@$1')
    .replace(DIR_BLOCK, '@$1/')
    .replace(SKILL_BLOCK, '/skill $1')
    // O bloco expandido vinha em linha própria; ao virar referência curta,
    // a quebra antes dela vira um espaço (sem mexer no resto do texto).
    .replace(/[ \t]*\n[ \t]*(?=@[\w./-])/g, ' ')
    .replace(/[ \t]{2,}/g, ' ')
    .replace(/\n{3,}/g, '\n\n')
    .trim();
  // Só blocos + espaço em branco: ainda assim há uma referência legível.
  return compact || text.trim();
}
