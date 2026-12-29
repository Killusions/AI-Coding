    # Include one recent match in the existing editor report. Up still queries full history.
    emulate -L zsh
    local REPLY='' candidate
    local i
    # The newest entry may be visible to fc before zsh/parameter enumerates it.
    if [[ ${__ai_history_event:-} != $HISTCMD ]]; then
      typeset -g __ai_history_event=$HISTCMD
      typeset -g __ai_last_command="$(builtin fc -ln -1 2>/dev/null)"
    fi
    if [[ -n $BUFFER && $BUFFER != *$'\n'* && $KEYMAP != vicmd ]] && (( CURSOR == ${#BUFFER} )) && zmodload zsh/parameter; then
      for i in latest ${(Onk)history}; do
        if [[ $i == latest ]]; then
          candidate=$__ai_last_command
        else
          candidate=${history[$i]-}
        fi
        if [[ $candidate == "$BUFFER"?* && $candidate != *[[:cntrl:]]* ]]; then
          __terminaste_escape_json_value "$candidate"
          break
        fi
      done
    fi
