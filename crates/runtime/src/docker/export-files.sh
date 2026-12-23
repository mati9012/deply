input=/tmp/deply/input
output=/tmp/deply/output
mkdir -p "$input" "$output"
printf 'FROM scratch\nCOPY . /\n' > "$input/Dockerfile"
buildctl-daemonless.sh "$@" \
    --opt=dockerfilekey=dockerfile \
    --local=dockerfile="$input" \
    --output=type=local,dest="$output" >&2
cd "$output"
printf '%s\n' "$0" > /tmp/deply/paths
while IFS= read -r path; do
    kind=source
    if [ ! -e "$path" ] && [ ! -L "$path" ]; then
        kind=missing
        mkdir -p "$path"
    elif [ -d "$path" ] && [ -z "$(find "$path" ! -type d ! -name .gitkeep ! -name .gitignore | head -n 1)" ]; then
        kind=data
    fi
    checksum=$(find "$path" -type f -print0 | sort -z | xargs -0 -r sha256sum | sha256sum)
    echo "$kind ${checksum%% *} $path"
done < /tmp/deply/paths
echo
tar -cf - -T /tmp/deply/paths
