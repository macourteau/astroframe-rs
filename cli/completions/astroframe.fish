# Print an optspec for argparse to handle cmd's options that are independent of any subcommand.
function __fish_astroframe_global_optspecs
    string join \n h/help V/version
end

function __fish_astroframe_needs_command
    # Figure out if the current invocation already has a command.
    set -l cmd (commandline -opc)
    set -e cmd[1]
    argparse -s (__fish_astroframe_global_optspecs) -- $cmd 2>/dev/null
    or return
    if set -q argv[1]
        # Also print the command, so this can be used to figure out what it is.
        echo $argv[1]
        return 1
    end
    return 0
end

function __fish_astroframe_using_subcommand
    set -l cmd (__fish_astroframe_needs_command)
    test -z "$cmd"
    and return 1
    contains -- $cmd[1] $argv
end

complete -c astroframe -n "__fish_astroframe_needs_command" -s h -l help -d 'Print help'
complete -c astroframe -n "__fish_astroframe_needs_command" -s V -l version -d 'Print version'
complete -c astroframe -n "__fish_astroframe_needs_command" -f -a "convert" -d 'Convert frames between FITS and XISF'
complete -c astroframe -n "__fish_astroframe_needs_command" -f -a "info" -d 'Show what frames hold, without reading their pixels'
complete -c astroframe -n "__fish_astroframe_needs_command" -f -a "help" -d 'Print this message or the help of the given subcommand(s)'
complete -c astroframe -n "__fish_astroframe_using_subcommand convert" -l to -d 'Format to convert to' -r -f -a "fits\t''
xisf\t''"
complete -c astroframe -n "__fish_astroframe_using_subcommand convert" -l out-dir -d 'Put the outputs in this directory, which must exist' -r -F
complete -c astroframe -n "__fish_astroframe_using_subcommand convert" -s o -l output -d 'Name the output of a single input' -r -F
complete -c astroframe -n "__fish_astroframe_using_subcommand convert" -l codec -d 'XISF: compress data blocks' -r -f -a "zlib\t''
lz4\t''
zstd\t''"
complete -c astroframe -n "__fish_astroframe_using_subcommand convert" -l checksum -d 'XISF: store a checksum of each data block' -r -f -a "sha-1\t''
sha-256\t''
sha-512\t''
sha3-256\t''
sha3-512\t''"
complete -c astroframe -n "__fish_astroframe_using_subcommand convert" -l bounds -d 'XISF: range of the images that state no usable one, as two numbers' -r
complete -c astroframe -n "__fish_astroframe_using_subcommand convert" -l map -d 'FITS: write the property ID as the keyword KEYWORD (repeatable)' -r
complete -c astroframe -n "__fish_astroframe_using_subcommand convert" -l lossy -d 'XISF: convert samples the format cannot hold to physical values of this type' -r -f -a "float32\t''
float64\t''"
complete -c astroframe -n "__fish_astroframe_using_subcommand convert" -l force -d 'Replace outputs that exist, but never a frame given to this run'
complete -c astroframe -n "__fish_astroframe_using_subcommand convert" -s n -l dry-run -d 'Print each report and write nothing'
complete -c astroframe -n "__fish_astroframe_using_subcommand convert" -l shuffle -d 'XISF: shuffle bytes before compressing them, which usually helps'
complete -c astroframe -n "__fish_astroframe_using_subcommand convert" -l rgb -d 'XISF: mark images of three or more channels that state no colour space as RGB'
complete -c astroframe -n "__fish_astroframe_using_subcommand convert" -l strict -d 'Skip an input that would lose anything'
complete -c astroframe -n "__fish_astroframe_using_subcommand convert" -l lenient -d 'Write items the format\'s specification forbids'
complete -c astroframe -n "__fish_astroframe_using_subcommand convert" -s q -l quiet -d 'Print only the counts and the errors'
complete -c astroframe -n "__fish_astroframe_using_subcommand convert" -s v -l verbose -d 'Print every finding, the layout of each image and the memory used'
complete -c astroframe -n "__fish_astroframe_using_subcommand convert" -s h -l help -d 'Print help (see more with \'--help\')'
complete -c astroframe -n "__fish_astroframe_using_subcommand info" -l metadata -d 'Print every keyword and property, with its value'
complete -c astroframe -n "__fish_astroframe_using_subcommand info" -l json -d 'Print one JSON document'
complete -c astroframe -n "__fish_astroframe_using_subcommand info" -s h -l help -d 'Print help (see more with \'--help\')'
complete -c astroframe -n "__fish_astroframe_using_subcommand help; and not __fish_seen_subcommand_from convert info help" -f -a "convert" -d 'Convert frames between FITS and XISF'
complete -c astroframe -n "__fish_astroframe_using_subcommand help; and not __fish_seen_subcommand_from convert info help" -f -a "info" -d 'Show what frames hold, without reading their pixels'
complete -c astroframe -n "__fish_astroframe_using_subcommand help; and not __fish_seen_subcommand_from convert info help" -f -a "help" -d 'Print this message or the help of the given subcommand(s)'
