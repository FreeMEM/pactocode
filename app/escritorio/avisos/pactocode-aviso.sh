#!/usr/bin/env bash
# Gancho de los agentes (Claude Code, Codex CLI, Gemini CLI…) para PactoCode: avisa de que una consola te necesita.
#   espera  (Claude y Gemini: Notification): pide permiso o lleva rato esperando
#   termina (Claude y Codex: Stop · Gemini: AfterAgent): ha terminado su turno
#   sigue   (Claude y Codex: UserPromptSubmit · Gemini: BeforeAgent): le has escrito; el aviso se quita
#   permiso codex (Codex: PermissionRequest): pide permiso; es su "espera", porque Codex no tiene Notification
# Las configuraciones conectadas antes traen además "permiso claude" y "antes AGENTE", del modo desatendido, que ya no
# existe: no hacen nada. PactoCode nunca decide un permiso; el agente pregunta como siempre.
# Lee por la entrada el JSON del gancho (message y session_id, si vienen). Solo hace algo en las consolas abiertas desde
# PactoCode, que traen PACTOCODE_BARRA y PACTOCODE_PUERTO; fuera de ellas sale sin más. Nunca falla ni bloquea al
# agente: como mucho espera 2 segundos. PactoCode deja una copia al día en su carpeta de datos.
[ -n "$PACTOCODE_BARRA" ] && [ -n "$PACTOCODE_PUERTO" ] || exit 0
evento="${1:-espera}"
case "$evento ${2:-}" in
  "permiso codex") evento=espera ;;
  permiso*|antes*) exit 0 ;;
esac
input=$(cat)
mensaje=$(printf '%s' "$input" | jq -r '.message // empty' 2>/dev/null)
sesion=$(printf '%s' "$input" | jq -r '.session_id // empty' 2>/dev/null)
jq -nc --arg b "$PACTOCODE_BARRA" --arg e "$evento" --arg m "$mensaje" --arg s "$sesion" '{barra: $b, evento: $e, mensaje: $m, sesion: $s}' 2>/dev/null \
  | curl -s -m 2 -o /dev/null -X POST -H 'Content-Type: application/json' --data-binary @- "http://127.0.0.1:$PACTOCODE_PUERTO/api/aviso"
exit 0
