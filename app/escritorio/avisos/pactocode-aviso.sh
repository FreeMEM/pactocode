#!/usr/bin/env bash
# Gancho de los agentes (Claude Code, Codex CLI, Gemini CLI…) para PactoCode: avisa de que una consola te necesita.
#   espera  (Claude y Gemini: Notification): pide permiso o lleva rato esperando
#   termina (Claude y Codex: Stop · Gemini: AfterAgent): ha terminado su turno
#   sigue   (Claude y Codex: UserPromptSubmit · Gemini: BeforeAgent): le has escrito; el aviso se quita
#   permiso AGENTE (Claude y Codex: PermissionRequest) y antes AGENTE (Claude y Codex: PreToolUse · Gemini: BeforeTool):
#           el modo desatendido decide con su lista blanca; escribe la decisión que le dé PactoCode, o nada (el agente
#           pregunta como siempre). Si PactoCode no contesta en 3 segundos, nada. Con el modo apagado (sin la marca
#           desatendido.encendido en la carpeta de datos) ni siquiera pregunta. En Codex, que no tiene Notification, un
#           permiso que nadie decide avisa además como "espera".
# Lee por la entrada el JSON del gancho (message y session_id, si vienen). Solo hace algo en las consolas abiertas desde
# PactoCode, que traen PACTOCODE_BARRA y PACTOCODE_PUERTO; fuera de ellas sale sin más. Nunca falla ni bloquea al
# agente: como mucho espera 2 segundos (3 los de permisos). PactoCode deja una copia al día en su carpeta de datos.
[ -n "$PACTOCODE_BARRA" ] && [ -n "$PACTOCODE_PUERTO" ] || exit 0
evento="${1:-espera}"
input=$(cat)
if [ "$evento" = permiso ] || [ "$evento" = antes ]; then
  # La barra vive en <datos>/barras/: la marca del modo, en <datos>.
  salida=""
  if [ -e "$(dirname "$(dirname "$PACTOCODE_BARRA")")/desatendido.encendido" ]; then
    salida=$(printf '%s' "$input" | jq -c --arg b "$PACTOCODE_BARRA" --arg e "$evento" --arg a "${2:-claude}" '{barra: $b, evento: $e, agente: $a, entrada: .}' 2>/dev/null \
      | curl -s -m 3 -X POST -H 'Content-Type: application/json' --data-binary @- "http://127.0.0.1:$PACTOCODE_PUERTO/api/permiso" \
      | jq -c '.salida // empty' 2>/dev/null)
  fi
  if [ -n "$salida" ]; then
    printf '%s\n' "$salida"
    exit 0
  fi
  [ "$evento" = permiso ] && [ "${2:-}" = codex ] || exit 0
  evento=espera
fi
mensaje=$(printf '%s' "$input" | jq -r '.message // empty' 2>/dev/null)
sesion=$(printf '%s' "$input" | jq -r '.session_id // empty' 2>/dev/null)
jq -nc --arg b "$PACTOCODE_BARRA" --arg e "$evento" --arg m "$mensaje" --arg s "$sesion" '{barra: $b, evento: $e, mensaje: $m, sesion: $s}' 2>/dev/null \
  | curl -s -m 2 -o /dev/null -X POST -H 'Content-Type: application/json' --data-binary @- "http://127.0.0.1:$PACTOCODE_PUERTO/api/aviso"
exit 0
