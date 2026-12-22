import { Link } from "react-router";
import { useMessages } from "../language";

export function NotFound() {
  const messages = useMessages();
  return (
    <div className="stack">
      <h1>{messages.notFoundTitle}</h1>
      <Link to="/">{messages.backToOverview}</Link>
    </div>
  );
}
