import { useTranslation } from "react-i18next";
import { QueryError } from "../QueryError";
import { describeProblem, needsUpdate } from "./accessLogic";

/** Why the access cannot be shown. An older core gets the way out, and no button to try again. */
export function AccessProblem({ error, onRetry }: { error: Error; onRetry: () => void }) {
	const { t } = useTranslation("common");
	return <QueryError error={new Error(t(describeProblem(error)))} onRetry={needsUpdate(error) ? undefined : onRetry} />;
}
