# Efeitos sonoros da GUI

Gerados com ElevenLabs (modelo `eleven_text_to_sound_v2`) em 2026-12-09 e
processados com ffmpeg: silêncio inicial removido, duração limitada, fade-out de
250 ms, loudnorm (I=-20, TP=-3), mono, 24 kHz, PCM 16 bits.

| arquivo | evento | prompt (resumo) |
|---|---|---|
| send.wav | mensagem enviada | whoosh-pop curto e vítreo |
| done.wav | resposta concluída | duas notas suaves de marimba ascendentes |
| approval.wav | aprovação pendente | dois toques de sino na mesma nota |
| error.wav | erro | dois tons graves descendentes, abafados |

Embutidos no binário (`include_bytes!` em `src/audio.rs`). Desligáveis em
Configurações ou com `KAI_GUI_SOUNDS=0`.
