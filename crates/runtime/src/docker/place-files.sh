cd /mnt
find . -type d | while IFS= read -r path; do
    if [ ! -d "/files/$path" ]; then
        mkdir -p "/files/$path"
        chown "$(stat -c %u:%g "$path")" "/files/$path"
    fi
done
find . ! -type d | while IFS= read -r path; do
    if [ -d "/files/$path" ] && [ ! -L "/files/$path" ]; then
        rmdir "/files/$path"
    fi
    cp -pP "$path" "/files/$path.deply-next"
    mv -f "/files/$path.deply-next" "/files/$path"
done
