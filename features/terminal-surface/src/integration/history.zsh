    # Include one recent match in the existing editor report. Up still queries full history.
    local REPLY='' candidate
    local i
    if [[ -n $BUFFER && $BUFFER != *$'\n'* && $KEYMAP != vicmd ]] && (( CURSOR == ${#BUFFER} )) && zmodload zsh/parameter; then
      for i in ${(Onk)history}; do
        candidate=${history[$i]-}
        if [[ $candidate == "$BUFFER"?* && $candidate != *[[:cntrl:]]* ]]; then
          __terminaste_escape_json_value "$candidate"
          break
        fi
      done
    fi
