    # Include one recent match in the existing editor report. Up still queries full history.
    local REPLY='' candidate
    local -i i
    if [[ -n $BUFFER && $BUFFER != *$'\n'* && $KEYMAP != vicmd ]] && (( CURSOR == ${#BUFFER} )) && zmodload zsh/parameter; then
      for (( i = HISTCMD - 1; i > 0 && i >= HISTCMD - 512; --i )); do
        candidate=${history[$i]-}
        if [[ $candidate == "$BUFFER"?* && $candidate != *$'\n'* ]] && (( ${#candidate} < COLUMNS )); then
          __terminaste_escape_json_value "$candidate"
          break
        fi
      done
    fi
