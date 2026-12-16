import argparse
import os
import sys
import threading
from fastapi import FastAPI, HTTPException
from fastapi.middleware.cors import CORSMiddleware
from pydantic import BaseModel
import uvicorn

app = FastAPI()

# Add CORS middleware to allow requests from your Tauri app / frontend
app.add_middleware(
    CORSMiddleware,
    allow_origins=["*"],
    allow_credentials=False,
    allow_methods=["*"],
    allow_headers=["*"],
)

_converter = None
_converter_lock = threading.Lock()

_nlp_state = None
_nlp_lock = threading.Lock()


def get_converter():
    global _converter
    if _converter is None:
        with _converter_lock:
            if _converter is None:
                from docling.document_converter import DocumentConverter

                _converter = DocumentConverter()
    return _converter


def _configure_nltk_data_path(nltk_module):
    candidates = []
    if hasattr(sys, "_MEIPASS"):
        candidates.append(os.path.join(sys._MEIPASS, "nltk_data"))
    candidates.append(os.path.join(os.path.dirname(os.path.abspath(__file__)), "nltk_data"))
    for path in reversed(candidates):
        if os.path.isdir(path) and path not in nltk_module.data.path:
            nltk_module.data.path.insert(0, path)


def get_nlp_resources():
    global _nlp_state
    if _nlp_state is None:
        with _nlp_lock:
            if _nlp_state is None:
                import spacy
                import nltk
                from nltk.wsd import lesk
                from nltk.corpus import wordnet, stopwords

                _configure_nltk_data_path(nltk)
                nlp = spacy.load("en_core_web_sm")
                stop_words = set(stopwords.words("english"))
                _nlp_state = (nlp, stop_words, lesk, wordnet)
    return _nlp_state

class ConvertRequest(BaseModel):
    path: str

class PromptRequest(BaseModel):
    prompt: str
    max_synonyms_per_word: int = 2

@app.get("/health")
def health():
    return {"status": "ok"}

@app.post("/convert")
def convert_pdf(req: ConvertRequest):
    try:
        result = get_converter().convert(req.path)
        markdown = result.document.export_to_markdown()
        return {"markdown": markdown}
    except Exception as e:
        raise HTTPException(status_code=500, detail=str(e))

def get_wordnet_pos(spacy_pos, wordnet):
    if spacy_pos.startswith('J'):
        return wordnet.ADJ
    elif spacy_pos.startswith('V'):
        return wordnet.VERB
    elif spacy_pos.startswith('N'):
        return wordnet.NOUN
    elif spacy_pos.startswith('R'):
        return wordnet.ADV
    return None

@app.post("/enhance-prompt")
def enhance_prompt(req: PromptRequest):
    try:
        nlp, stop_words, lesk, wordnet = get_nlp_resources()
        doc = nlp(req.prompt)
        context_tokens = [t.text for t in doc]
        expansions = []
        seen = set()

        for token in doc:
            # 1. Skip punctuation, spaces, stopwords, short words, numbers
            if (
                token.is_punct
                or token.is_space
                or token.like_num
                or len(token.text) <= 2
                or token.text.lower() in stop_words
            ):
                continue

            # 2. Skip acronyms (e.g., RAG, API, LLM), proper nouns, and named entities
            if token.is_upper or token.pos_ == "PROPN" or token.ent_type_:
                continue

            wn_pos = get_wordnet_pos(token.tag_, wordnet)
            if not wn_pos:
                continue

            lemma = token.lemma_.lower()
            seen.add(lemma)
            seen.add(token.text.lower())

            # 3. Use Lesk algorithm for context-aware Word Sense Disambiguation
            best_synset = lesk(context_tokens, lemma, pos=wn_pos)
            synsets = [best_synset] if best_synset else wordnet.synsets(lemma, pos=wn_pos)[:1]

            word_synonyms = []
            for synset in synsets:
                if not synset:
                    continue
                for lemma_name in synset.lemma_names():
                    clean_name = lemma_name.replace("_", " ").lower()
                    # Filter out identical words, already-seen terms, and weird hyphenations
                    if clean_name not in seen and "-" not in clean_name:
                        word_synonyms.append(clean_name)
                        seen.add(clean_name)
                    if len(word_synonyms) >= req.max_synonyms_per_word:
                        break
                if len(word_synonyms) >= req.max_synonyms_per_word:
                    break

            expansions.extend(word_synonyms)

        # 4. Append related terms cleanly without mangling the core sentence syntax
        if expansions:
            enhanced_prompt = f"{req.prompt.strip()} (related terms: {', '.join(expansions)})"
        else:
            enhanced_prompt = req.prompt.strip()

        return {
            "original_prompt": req.prompt,
            "enhanced_prompt": enhanced_prompt,
            "keywords": expansions,
        }
        
    except Exception as e:
        raise HTTPException(status_code=500, detail=str(e))
if __name__ == "__main__":
    parser = argparse.ArgumentParser(description="Dockling backend server")
    parser.add_argument(
        "--port",
        type=int,
        default=int(os.environ.get("DOCKLING_PORT", "48484")),
        help="Port to bind the server to",
    )
    args = parser.parse_args()
    uvicorn.run(app, host="127.0.0.1", port=args.port)