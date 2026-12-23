input=/tmp/deply/input
output=/tmp/deply/output
mkdir -p "$input" "$output"
position=0
{
    echo "FROM scratch"
    for path in $0; do
        position=$((position + 1))
        echo "COPY ${path%?}[${path#"${path%?}"}] /$position/"
    done
} > "$input/Dockerfile"
buildctl-daemonless.sh "$@" \
    --opt=dockerfilekey=dockerfile \
    --local=dockerfile="$input" \
    --output=type=local,dest="$output" >&2
position=0
for path in $0; do
    position=$((position + 1))
    file="$output/$position/${path##*/}"
    if [ -f "$file" ] && [ ! -L "$file" ]; then
        echo "$path"
        head -c 65537 "$file"
        exit
    fi
done
