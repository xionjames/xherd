#!/bin/sh
# A fake ACP agent for tests: JSON-RPC lines on stdin/stdout, never a real
# runtime. Every line it reads is appended to $FAKE_ACP_LOG.
#   FAKE_ACP_LOAD=1        advertises loadSession
#   FAKE_ACP_PERMISSION=1  asks for a permission before answering a prompt
#   FAKE_ACP_FS=1          sends an fs/read_text_file request after initialize
#   FAKE_ACP_ERROR=1       answers a prompt with an error
#   FAKE_ACP_TEXT=…        a last message after the tool call (JSON-escaped text)
log="${FAKE_ACP_LOG:-/dev/null}"
out() { printf '%s\n' "$1"; }
upd() { out "{\"jsonrpc\":\"2.0\",\"method\":\"session/update\",\"params\":{\"sessionId\":\"fake-1\",\"update\":$1}}"; }
finish() {
  upd '{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"Hello "}}'
  upd '{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"world"}}'
  upd '{"sessionUpdate":"tool_call","toolCallId":"t1","title":"ls","kind":"execute","status":"in_progress"}'
  upd '{"sessionUpdate":"tool_call_update","toolCallId":"t1","status":"completed"}'
  [ -n "$FAKE_ACP_TEXT" ] && upd "{\"sessionUpdate\":\"agent_message_chunk\",\"content\":{\"type\":\"text\",\"text\":\"$FAKE_ACP_TEXT\"}}"
  out "{\"id\":$1,\"jsonrpc\":\"2.0\",\"result\":{\"stopReason\":\"end_turn\"}}"
}
prompt=""
while IFS= read -r line; do
  printf '%s\n' "$line" >> "$log"
  id=$(printf '%s' "$line" | sed -n 's/^{"id":\([0-9]*\),.*/\1/p')
  method=$(printf '%s' "$line" | sed -n 's/.*"method":"\([a-z_/]*\)".*/\1/p')
  if [ -n "$prompt" ] && [ "$id" = 100 ] && [ -z "$method" ]; then
    p=$prompt; prompt=""; finish "$p"; continue
  fi
  case "$method" in
    initialize)
      caps=false; [ "$FAKE_ACP_LOAD" = 1 ] && caps=true
      out "{\"id\":$id,\"jsonrpc\":\"2.0\",\"result\":{\"protocolVersion\":1,\"agentCapabilities\":{\"loadSession\":$caps}}}"
      [ "$FAKE_ACP_FS" = 1 ] && out '{"id":101,"jsonrpc":"2.0","method":"fs/read_text_file","params":{"path":"/x"}}'
      ;;
    session/new)
      out "{\"id\":$id,\"jsonrpc\":\"2.0\",\"result\":{\"sessionId\":\"fake-1\"}}" ;;
    session/load)
      upd '{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"OLD HISTORY"}}'
      out "{\"id\":$id,\"jsonrpc\":\"2.0\",\"result\":{}}" ;;
    session/prompt)
      if [ "$FAKE_ACP_HOLD" = 1 ]; then
        :
      elif [ "$FAKE_ACP_ERROR" = 1 ]; then
        out "{\"id\":$id,\"jsonrpc\":\"2.0\",\"error\":{\"code\":-32000,\"message\":\"boom\"}}"
      elif [ "$FAKE_ACP_PERMISSION" = 1 ]; then
        prompt=$id
        out '{"id":100,"jsonrpc":"2.0","method":"session/request_permission","params":{"sessionId":"fake-1","toolCall":{"toolCallId":"t1","title":"rm -rf x","kind":"execute","rawInput":{"command":"rm -rf x"}},"options":[{"optionId":"o-once","name":"Allow","kind":"allow_once"},{"optionId":"o-always","name":"Always","kind":"allow_always"},{"optionId":"o-no","name":"Reject","kind":"reject_once"}]}}'
      else
        finish "$id"
      fi ;;
  esac
done
