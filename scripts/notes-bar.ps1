# Dot-source this file to click notes bar rows by the note they must hold.
#   . "$PSScriptRoot\notes-bar.ps1"
#   Note-Row click 'Seeded Space 2' 1                  # a step on row 1
#   Note-Row click 'Seeded Space 2' 1 @{ button = 'right' }
#
# The bar's tree draws a row as the probe `tree-note` and its number, so a
# replay alone would click whatever note sits there. Save-Replay calls
# Save-NoteRows with the steps it writes, and Invoke-Flumen calls
# Assert-NoteRows with the app's output: each step's row must have held the
# named note in the last list --report-focus printed before the step ran, or
# the check stops there. It numbers rows as the report does, so it is for a
# seeded folder with no folders in the bar, whose rows would count too.

$script:noteRows = [Collections.Generic.List[object]]::new()

function Note-Row([string]$kind, [string]$title, [int]$nth, [hashtable]$with = @{}) {
    $step = @{ $kind = 'tree-note'; nth = $nth } + $with
    $script:noteRows.Add([pscustomobject]@{ Step = $step; Title = $title })
    $step
}

# Writes the titles the steps of one replay expect, by step number, beside it.
function Save-NoteRows([string]$replay, [object[]]$steps) {
    $named = @(for ($ix = 0; $ix -lt $steps.Count; $ix++) {
            $row = $script:noteRows | Where-Object { [object]::ReferenceEquals($_.Step, $steps[$ix]) } | Select-Object -First 1
            if ($row) { @{ ix = $ix; nth = $row.Step.nth; title = $row.Title } }
        })
    ConvertTo-Json -InputObject $named -Compress | Set-Content -Encoding utf8NoBOM "$replay.rows"
}

function Assert-NoteRows([string]$replay, [string[]]$lines) {
    $lists = [Collections.Generic.List[object]]::new()
    $ran = @{}
    foreach ($line in $lines) {
        if ($line -cmatch '^spaces-list .* unix-ms=(\d+)$') {
            $lists.Add([pscustomobject]@{ At = [long]$Matches[1]; Titles = [Collections.Generic.List[string]]::new() })
        } elseif ($line -cmatch '^spaces-row ix=\d+ title="((?:[^"\\]|\\.)*)"') {
            $lists[-1].Titles.Add(($Matches[1] -replace '\\(.)', '$1'))
        } elseif ($line -cmatch '^replay step=(\d+) \w+ unix-ms=(\d+)$') {
            $ran[[int]$Matches[1]] = [long]$Matches[2]
        }
    }
    foreach ($row in @(Get-Content -Raw "$replay.rows" | ConvertFrom-Json)) {
        $at = $ran[[int]$row.ix]
        if ($null -eq $at) { throw "step $($row.ix) of ${replay}, on the row of `"$($row.title)`", never ran" }
        $list = $lists | Where-Object At -le $at | Select-Object -Last 1
        if (-not $list) { throw "no notes bar list was reported before step $($row.ix) of $replay" }
        $held = if ($row.nth -lt $list.Titles.Count) { $list.Titles[$row.nth] } else { '(no row)' }
        if ($held -cne $row.title) { throw "step $($row.ix) of $replay hit row $($row.nth), which held `"$held`" and not `"$($row.title)`" (rows: $($list.Titles -join ' | '))" }
    }
}
