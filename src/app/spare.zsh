# Evaluated in the last line of the user's .zshrc
# (openspec/changes/warm-terminal D1). The shell sleeps before its first
# prompt until one line names the folder; that line is data, never code.
# Quoted throughout: the user's options (sh_word_split, glob_subst,
# ksh_arrays) hold here.
unset HERDR_SPARE_HOOK
_herdr_spare() {
  precmd_functions=("${precmd_functions[@]:#_herdr_spare}")
  unfunction _herdr_spare
  local item
  local -a items
  # The line must not show. In a subshell zsh does not learn the mode, and its
  # line editor turns the echo on again by itself. $TTY: an instant prompt
  # (powerlevel10k) holds the standard streams until its own precmd.
  : $(command stty -echo <$TTY)
  print -n $'\e[H\e[2J\e[3J\e]2;herdr-spare-ready\a' >$TTY
  IFS=$'\t' read -rA items <$TTY
  for item in "${items[@]}"; do
    case $item in
      cd\ *) export HERDR_ACTIVE_PANE_CWD="${item#cd }"; builtin cd -- "${item#cd }" ;;
      HERDR_ACTIVE_*=*) [[ ${item%%=*} == *[^A-Z_]* ]] || export "$item" ;;
    esac
  done
  # It ran already, in the folder the shell slept in.
  (( ! ${+functions[precmd]} )) || precmd
}
typeset -ga precmd_functions
precmd_functions=(_herdr_spare "${precmd_functions[@]}")
