import { type ChangeEvent, useState } from "react";
import { type EnvironmentFile, readEnvironmentFile } from "../environment-file";
import { useMessages } from "../language";

export function EnvironmentUpload({ onRead }: { onRead: (file: EnvironmentFile) => void }) {
  const { environment: texts } = useMessages();
  const [problem, setProblem] = useState<string>();
  const read = async (event: ChangeEvent<HTMLInputElement>) => {
    const input = event.target;
    const file = input.files?.[0];
    if (!file) {
      return;
    }
    const content = await readEnvironmentFile(file).catch(() => null);
    input.value = "";
    if (content && content.variables.length > 0) {
      setProblem(undefined);
      onRead(content);
    } else {
      setProblem(content ? texts.fileEmpty : texts.fileUnreadable);
    }
  };
  return (
    <>
      <label className="button upload">
        <input type="file" className="visually-hidden" onChange={read} />
        {texts.upload}
      </label>
      {problem && (
        <p className="tone-bad" role="alert">
          {problem}
        </p>
      )}
    </>
  );
}
