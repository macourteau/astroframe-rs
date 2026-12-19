
using namespace System.Management.Automation
using namespace System.Management.Automation.Language

Register-ArgumentCompleter -Native -CommandName 'astroframe' -ScriptBlock {
    param($wordToComplete, $commandAst, $cursorPosition)

    $commandElements = $commandAst.CommandElements
    $command = @(
        'astroframe'
        for ($i = 1; $i -lt $commandElements.Count; $i++) {
            $element = $commandElements[$i]
            if ($element -isnot [StringConstantExpressionAst] -or
                $element.StringConstantType -ne [StringConstantType]::BareWord -or
                $element.Value.StartsWith('-') -or
                $element.Value -eq $wordToComplete) {
                break
        }
        $element.Value
    }) -join ';'

    $completions = @(switch ($command) {
        'astroframe' {
            [CompletionResult]::new('-h', '-h', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('--help', '--help', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('-V', '-V ', [CompletionResultType]::ParameterName, 'Print version')
            [CompletionResult]::new('--version', '--version', [CompletionResultType]::ParameterName, 'Print version')
            [CompletionResult]::new('convert', 'convert', [CompletionResultType]::ParameterValue, 'Convert frames between FITS and XISF')
            [CompletionResult]::new('info', 'info', [CompletionResultType]::ParameterValue, 'Show what frames hold, without reading their pixels')
            [CompletionResult]::new('help', 'help', [CompletionResultType]::ParameterValue, 'Print this message or the help of the given subcommand(s)')
            break
        }
        'astroframe;convert' {
            [CompletionResult]::new('--to', '--to', [CompletionResultType]::ParameterName, 'Format to convert to')
            [CompletionResult]::new('--out-dir', '--out-dir', [CompletionResultType]::ParameterName, 'Put the outputs in this directory, which must exist')
            [CompletionResult]::new('-o', '-o', [CompletionResultType]::ParameterName, 'Name the output of a single input')
            [CompletionResult]::new('--output', '--output', [CompletionResultType]::ParameterName, 'Name the output of a single input')
            [CompletionResult]::new('--codec', '--codec', [CompletionResultType]::ParameterName, 'XISF: compress data blocks')
            [CompletionResult]::new('--checksum', '--checksum', [CompletionResultType]::ParameterName, 'XISF: store a checksum of each data block')
            [CompletionResult]::new('--bounds', '--bounds', [CompletionResultType]::ParameterName, 'XISF: range of the images that state no usable one, as two numbers')
            [CompletionResult]::new('--map', '--map', [CompletionResultType]::ParameterName, 'FITS: write the property ID as the keyword KEYWORD (repeatable)')
            [CompletionResult]::new('--lossy', '--lossy', [CompletionResultType]::ParameterName, 'XISF: convert samples the format cannot hold to physical values of this type')
            [CompletionResult]::new('--force', '--force', [CompletionResultType]::ParameterName, 'Replace outputs that exist, but never a frame given to this run')
            [CompletionResult]::new('-n', '-n', [CompletionResultType]::ParameterName, 'Print each report and write nothing')
            [CompletionResult]::new('--dry-run', '--dry-run', [CompletionResultType]::ParameterName, 'Print each report and write nothing')
            [CompletionResult]::new('--shuffle', '--shuffle', [CompletionResultType]::ParameterName, 'XISF: shuffle bytes before compressing them, which usually helps')
            [CompletionResult]::new('--rgb', '--rgb', [CompletionResultType]::ParameterName, 'XISF: mark images of three or more channels that state no colour space as RGB')
            [CompletionResult]::new('--strict', '--strict', [CompletionResultType]::ParameterName, 'Skip an input that would lose anything')
            [CompletionResult]::new('--lenient', '--lenient', [CompletionResultType]::ParameterName, 'Write items the format''s specification forbids')
            [CompletionResult]::new('-q', '-q', [CompletionResultType]::ParameterName, 'Print only the counts and the errors')
            [CompletionResult]::new('--quiet', '--quiet', [CompletionResultType]::ParameterName, 'Print only the counts and the errors')
            [CompletionResult]::new('-v', '-v', [CompletionResultType]::ParameterName, 'Print every finding, the layout of each image and the memory used')
            [CompletionResult]::new('--verbose', '--verbose', [CompletionResultType]::ParameterName, 'Print every finding, the layout of each image and the memory used')
            [CompletionResult]::new('-h', '-h', [CompletionResultType]::ParameterName, 'Print help (see more with ''--help'')')
            [CompletionResult]::new('--help', '--help', [CompletionResultType]::ParameterName, 'Print help (see more with ''--help'')')
            break
        }
        'astroframe;info' {
            [CompletionResult]::new('--metadata', '--metadata', [CompletionResultType]::ParameterName, 'Print every keyword and property, with its value')
            [CompletionResult]::new('--json', '--json', [CompletionResultType]::ParameterName, 'Print one JSON document')
            [CompletionResult]::new('-h', '-h', [CompletionResultType]::ParameterName, 'Print help (see more with ''--help'')')
            [CompletionResult]::new('--help', '--help', [CompletionResultType]::ParameterName, 'Print help (see more with ''--help'')')
            break
        }
        'astroframe;help' {
            [CompletionResult]::new('convert', 'convert', [CompletionResultType]::ParameterValue, 'Convert frames between FITS and XISF')
            [CompletionResult]::new('info', 'info', [CompletionResultType]::ParameterValue, 'Show what frames hold, without reading their pixels')
            [CompletionResult]::new('help', 'help', [CompletionResultType]::ParameterValue, 'Print this message or the help of the given subcommand(s)')
            break
        }
        'astroframe;help;convert' {
            break
        }
        'astroframe;help;info' {
            break
        }
        'astroframe;help;help' {
            break
        }
    })

    $completions.Where{ $_.CompletionText -like "$wordToComplete*" } |
        Sort-Object -Property ListItemText
}
