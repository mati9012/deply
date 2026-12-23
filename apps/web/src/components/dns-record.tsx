import { useState } from "react";
import { useMessages } from "../language";

const COPIED_MS = 1600;

export function DnsRecord({ hostname, address }: { hostname: string; address: string }) {
  const { domains: texts } = useMessages();
  const [isCopied, setCopied] = useState(false);
  const copy = async () => {
    await navigator.clipboard.writeText(address);
    setCopied(true);
    setTimeout(() => setCopied(false), COPIED_MS);
  };
  return (
    <dl className="dns-record">
      <div>
        <dt>{texts.record.type}</dt>
        <dd className="mono">A</dd>
      </div>
      <div>
        <dt>{texts.record.name}</dt>
        <dd className="mono">{hostname}</dd>
      </div>
      <div>
        <dt>{texts.record.value}</dt>
        <dd className="mono">{address}</dd>
      </div>
      <button type="button" className="button" onClick={copy}>
        {isCopied ? texts.copied : texts.copy}
      </button>
    </dl>
  );
}
