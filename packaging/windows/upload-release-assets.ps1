param(
    [Parameter(Mandatory = $true, ValueFromRemainingArguments = $true)][string[]]$Files
)

$ErrorActionPreference = 'Stop'
[Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12
foreach ($name in 'GITEA_API', 'GITEA_REPOSITORY', 'GITEA_TOKEN', 'RELEASE_TAG') {
    if (-not [Environment]::GetEnvironmentVariable($name)) { throw "$name must be set" }
}
$repository = "$($env:GITEA_API.TrimEnd('/'))/repos/$env:GITEA_REPOSITORY"
$headers = @{ Authorization = "token $env:GITEA_TOKEN"; Accept = 'application/json' }

function Find-Release {
    try {
        Invoke-RestMethod -UseBasicParsing -Headers $headers -Uri "$repository/releases/tags/$([Uri]::EscapeDataString($env:RELEASE_TAG))"
    } catch {
        $response = $_.Exception.Response
        if ($response -and [int]$response.StatusCode -eq 404) { return $null }
        throw
    }
}

$release = Find-Release
if (-not $release) {
    $body = @{ tag_name = $env:RELEASE_TAG; name = $env:RELEASE_TAG } | ConvertTo-Json
    try {
        $release = Invoke-RestMethod -UseBasicParsing -Method Post -Headers $headers -ContentType 'application/json' -Body $body -Uri "$repository/releases"
    } catch {
        $release = Find-Release
        if (-not $release) { throw }
    }
}

$paths = foreach ($pattern in $Files) { (Resolve-Path $pattern).Path }
foreach ($file in $paths) {
    $name = Split-Path $file -Leaf
    foreach ($asset in @($release.assets | Where-Object { $_.name -eq $name })) {
        Invoke-RestMethod -UseBasicParsing -Method Delete -Headers $headers -Uri "$repository/releases/$($release.id)/assets/$($asset.id)" | Out-Null
    }
    $upload = "$repository/releases/$($release.id)/assets?name=$([Uri]::EscapeDataString($name))"
    curl.exe --fail --silent --show-error --header "Authorization: token $env:GITEA_TOKEN" --form "attachment=@$file" $upload | Out-Null
    if ($LASTEXITCODE -ne 0) { throw "$name could not be uploaded" }
    Write-Output "uploaded $name"
}
